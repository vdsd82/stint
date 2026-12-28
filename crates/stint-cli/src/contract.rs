//! Offline tooling for the structural GET reports emitted by `stint api`.
//! The schema vocabulary is intentionally limited to api::schema's output.
use clap::Subcommand;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    process::ExitCode,
};

#[derive(Subcommand)]
pub enum Command {
    /// Emit an OpenAPI 3.1 document without server URLs or example values.
    Openapi {
        report: PathBuf,
        #[arg(long, default_value = "Stint API")]
        title: String,
        #[arg(long, default_value = "1.0.0")]
        api_version: String,
    },
    /// Compare two reports. Exit 1 on potential breaking changes.
    Diff {
        before: PathBuf,
        after: PathBuf,
        #[arg(long)]
        fail_on_any: bool,
    },
    /// Check a local JSON response against a reported path template.
    Verify {
        report: PathBuf,
        path: String,
        response: PathBuf,
    },
    /// Generate synthetic JSON fixtures for each known response schema.
    Fixtures { report: PathBuf },
    /// Validate a fixture suite and report response schema coverage.
    Test {
        report: PathBuf,
        fixtures: PathBuf,
        #[arg(long)]
        require_all: bool,
    },
    /// Print a Markdown reference with nested response fields.
    Docs { report: PathBuf },
}

#[derive(Deserialize)]
struct Report {
    endpoints: Vec<Endpoint>,
}
#[derive(Deserialize)]
struct Endpoint {
    method: String,
    path: String,
    query: Vec<Param>,
    statuses: BTreeSet<u16>,
    mime: String,
    response: Option<Value>,
}
#[derive(Deserialize)]
struct Param {
    name: String,
    always_sent: bool,
}
type Routes = BTreeMap<String, Endpoint>;

fn read(path: &Path) -> Result<Value, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))
}

fn types(s: &Value) -> Vec<&str> {
    match &s["type"] {
        Value::String(t) => vec![t],
        Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
        _ => vec![],
    }
}
fn fields(s: &Value) -> impl Iterator<Item = (&String, &Value)> {
    s["properties"].as_object().into_iter().flatten()
}
fn required(s: &Value, key: &str) -> bool {
    s["required"]
        .as_array()
        .is_some_and(|a| a.iter().any(|v| v == key))
}
fn valid(s: &Value) -> bool {
    if s == &json!({}) {
        return true;
    }
    let t = types(s);
    let Some(kind) = t.first() else { return false };
    if s["type"].is_array()
        && (s["type"].as_array().unwrap().len() != 2
            || t.get(1) != Some(&"null")
            || *kind == "null")
    {
        return false;
    }
    let Some(obj) = s.as_object() else {
        return false;
    };
    match *kind {
        "string" | "integer" | "number" | "null" | "boolean" => obj.len() == 1,
        "array" => obj.len() == 2 && valid(&s["items"]),
        "object" if obj.contains_key("additionalProperties") => {
            obj.len() == 2 && valid(&s["additionalProperties"])
        }
        "object" => {
            obj.len() == 3
                && s["properties"].is_object()
                && fields(s).all(|(_, v)| valid(v))
                && s["required"].as_array().is_some_and(|a| {
                    a.iter()
                        .all(|k| k.as_str().is_some_and(|n| s["properties"].get(n).is_some()))
                })
        }
        _ => false,
    }
}
fn routes(path: &Path) -> Result<Routes, String> {
    let report: Report =
        serde_json::from_value(read(path)?).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut routes = Routes::new();
    let mut patterns = BTreeSet::new();
    for e in report.endpoints {
        let mut names = BTreeSet::new();
        let mut pattern = Vec::new();
        for part in e.path.split('/') {
            if let Some(name) = part.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
                if name.is_empty() || name.contains(['{', '}']) || !names.insert(name) {
                    return Err(format!("invalid path parameter in {}", e.path));
                }
                pattern.push("{}");
            } else if part.contains(['{', '}']) {
                return Err(format!("invalid path {}", e.path));
            } else {
                pattern.push(part)
            }
        }
        if e.method != "GET"
            || !e.path.starts_with('/')
            || e.path.contains(['?', '#'])
            || !patterns.insert(pattern.join("/"))
            || e.statuses.is_empty()
            || e.statuses.iter().any(|s| !(100..600).contains(s))
            || e.query.iter().any(|p| p.name.is_empty())
            || e.query
                .iter()
                .map(|p| &p.name)
                .collect::<BTreeSet<_>>()
                .len()
                != e.query.len()
            || e.response.as_ref().is_some_and(|s| !valid(s))
        {
            return Err(format!("invalid or duplicate GET contract for {}", e.path));
        }
        routes.insert(e.path.clone(), e);
    }
    Ok(routes)
}
fn openapi(routes: Routes, title: String, version: String) -> Value {
    let mut doc = json!({"openapi":"3.1.0","info":{"title":title,"version":version},"paths":{}});
    for (path, e) in routes {
        let mut params: Vec<_> = path
            .split('/')
            .filter_map(|part| part.strip_prefix('{')?.strip_suffix('}'))
            .map(|name| json!({"in":"path","name":name,"required":true,"schema":{"type":"string"}}))
            .collect();
        params.extend(e.query.iter().map(|p|json!({"in":"query","name":p.name,"required":false,"x-stint-always-sent":p.always_sent,"schema":{"type":"string"}})));
        let mut responses = json!({});
        for status in e.statuses {
            let mut response = json!({"description":format!("Observed HTTP {status}")});
            if (200..300).contains(&status)
                && !matches!(status, 204 | 205)
                && let Some(schema) = &e.response
            {
                let mime = e.mime.split(';').next().unwrap_or("").trim();
                let mime = if mime.ends_with("+json") || mime == "application/json" {
                    mime
                } else {
                    "application/json"
                };
                response["content"] = json!({(mime):{"schema":schema}});
            }
            responses[status.to_string()] = response;
        }
        doc["paths"][&path] = json!({"get":{"parameters":params,"responses":responses}});
    }
    doc
}

// Check only known fields. Never print the supplied response values.
fn verify(s: &Value, v: &Value, at: &str, errors: &mut Vec<String>) {
    let t = types(s);
    if t.is_empty() {
        return;
    }
    let matches = t.iter().any(|k| match *k {
        "null" => v.is_null(),
        "boolean" => v.is_boolean(),
        "number" => v.is_number(),
        "integer" => v.is_i64() || v.is_u64() || v.as_f64().is_some_and(|n| n.fract() == 0.0),
        "string" => v.is_string(),
        "array" => v.is_array(),
        "object" => v.is_object(),
        _ => false,
    });
    if !matches {
        errors.push(format!("{at}: expected {}", t.join(" or ")));
        return;
    }
    if let Some(items) = v.as_array() {
        for (i, item) in items.iter().enumerate() {
            verify(&s["items"], item, &format!("{at}[{i}]"), errors)
        }
    }
    if let Some(obj) = v.as_object() {
        for (name, child) in fields(s) {
            if let Some(item) = obj.get(name) {
                verify(child, item, &format!("{at}.{name}"), errors)
            } else if required(s, name) {
                errors.push(format!("{at}.{name}: missing"))
            }
        }
        if let Some(child) = s.get("additionalProperties") {
            for item in obj.values() {
                verify(child, item, &format!("{at}.*"), errors)
            }
        }
    }
}

#[derive(Default)]
struct Changes {
    breaking: Vec<String>,
    other: Vec<String>,
}
impl Changes {
    fn schema(&mut self, a: &Value, b: &Value, at: &str) {
        if a == b {
            return;
        }
        let old = types(a);
        let new = types(b);
        if old != new {
            let compatible = old.is_empty()
                || (!new.is_empty()
                    && new
                        .iter()
                        .all(|k| old.contains(k) || (*k == "integer" && old.contains(&"number"))));
            let out = if compatible {
                &mut self.other
            } else {
                &mut self.breaking
            };
            out.push(format!("{at}: {old:?} -> {new:?}"));
        }
        for (name, child) in fields(a) {
            let field = format!("{at}.{name}");
            if let Some(next) = b["properties"].get(name) {
                if required(a, name) && !required(b, name) {
                    self.breaking.push(format!("{field}: now optional"))
                }
                if !required(a, name) && required(b, name) {
                    self.other.push(format!("{field}: now required"))
                }
                self.schema(child, next, &field)
            } else {
                self.breaking.push(format!("{field}: removed"))
            }
        }
        for (name, _) in fields(b) {
            if a["properties"].get(name).is_none() {
                self.other.push(format!("{at}.{name}: added"))
            }
        }
        for (key, suffix) in [("items", "[]"), ("additionalProperties", ".*")] {
            if a.get(key).is_some() || b.get(key).is_some() {
                self.schema(&a[key], &b[key], &format!("{at}{suffix}"))
            }
        }
    }
    fn compare(&mut self, before: Routes, after: Routes) {
        for (path, a) in &before {
            let Some(b) = after.get(path) else {
                self.breaking.push(format!("{path}: removed"));
                continue;
            };
            for status in a.statuses.difference(&b.statuses) {
                let out = if (200..300).contains(status) {
                    &mut self.breaking
                } else {
                    &mut self.other
                };
                out.push(format!("{path}: lost HTTP {status}"))
            }
            for status in b.statuses.difference(&a.statuses) {
                self.other.push(format!("{path}: added HTTP {status}"))
            }
            if a.mime != b.mime {
                self.breaking.push(format!("{path}: media type changed"))
            }
            for p in &a.query {
                if !b.query.iter().any(|q| p.name == q.name) {
                    self.breaking
                        .push(format!("{path}: query {} removed", p.name))
                }
            }
            for p in &b.query {
                let prev = a.query.iter().find(|q| p.name == q.name);
                if prev.map(|q| q.always_sent) != Some(p.always_sent) {
                    self.other.push(format!(
                        "{path}: query {} always_sent={}",
                        p.name, p.always_sent
                    ))
                }
            }
            self.schema(
                a.response.as_ref().unwrap_or(&Value::Null),
                b.response.as_ref().unwrap_or(&Value::Null),
                path,
            );
            if a.response.is_some() && b.response.is_none() {
                self.breaking.push(format!("{path}: response schema lost"))
            }
            if a.response.is_none() && b.response.is_some() {
                self.other.push(format!("{path}: response schema added"))
            }
        }
        for path in after.keys() {
            if !before.contains_key(path) {
                self.other.push(format!("{path}: added"))
            }
        }
    }
}

fn describe(s: &Value, at: &str, indent: usize) {
    let t = types(s);
    println!(
        "{}- {} — {}",
        "  ".repeat(indent),
        at,
        if t.is_empty() {
            "unknown".into()
        } else {
            t.join(" or ")
        }
    );
    for (name, child) in fields(s) {
        describe(
            child,
            &format!(
                "`{}`{}",
                escape(name),
                if required(s, name) { "" } else { " (optional)" }
            ),
            indent + 1,
        )
    }
    for (key, label) in [
        ("items", "Array item"),
        ("additionalProperties", "Map value"),
    ] {
        if let Some(child) = s.get(key) {
            describe(child, label, indent + 1)
        }
    }
}
fn escape(s: &str) -> String {
    s.replace('`', "%60").replace(['\n', '\r'], " ")
}
// Only synthesize structural examples. A fixture is not evidence that the
// service returns that value or that the field accepts arbitrary input.
fn sample(schema: &Value) -> Value {
    match types(schema).first().copied() {
        Some("integer") => json!(1),
        Some("number") => json!(1.5),
        Some("boolean") => json!(true),
        Some("string") => json!("example"),
        Some("array") => json!([sample(&schema["items"])]),
        Some("object") if schema.get("additionalProperties").is_some() => {
            json!({"example":sample(&schema["additionalProperties"])})
        }
        Some("object") => Value::Object(
            fields(schema)
                .map(|(k, v)| (k.clone(), sample(v)))
                .collect(),
        ),
        _ => Value::Null,
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fixture {
    path: String,
    response: Value,
}

fn test_suite(routes: Routes, path: &Path, require_all: bool) -> Result<bool, String> {
    let suite: Vec<Fixture> =
        serde_json::from_value(read(path)?).map_err(|e| format!("{}: {e}", path.display()))?;
    if suite.is_empty() {
        return Err("fixture suite is empty".into());
    }
    let mut uncovered: BTreeSet<_> = routes
        .iter()
        .filter(|(_, e)| e.response.is_some())
        .map(|(p, _)| p)
        .collect();
    let total = uncovered.len();
    let mut failures = Vec::new();
    for (i, item) in suite.iter().enumerate() {
        let mut errors = Vec::new();
        if let Some(schema) = routes.get(&item.path).and_then(|e| e.response.as_ref()) {
            uncovered.remove(&item.path);
            verify(schema, &item.response, "$", &mut errors);
        } else {
            errors.push("unknown path or missing schema".to_owned())
        }
        if !errors.is_empty() {
            failures.push(json!({"index":i,"path":item.path,"errors":errors}))
        }
    }
    println!(
        "{:#}",
        json!({"tested":suite.len(),"failures":failures,"knownSchemas":total,"covered":total-uncovered.len(),"uncovered":uncovered})
    );
    Ok(failures.is_empty() && (!require_all || uncovered.is_empty()))
}

fn execute(cmd: Command) -> Result<bool, String> {
    match cmd {
        Command::Openapi {
            report,
            title,
            api_version: version,
        } => println!("{:#}", openapi(routes(&report)?, title, version)),
        Command::Fixtures { report } => {
            let fixtures: Vec<_> = routes(&report)?
                .into_iter()
                .filter_map(|(path, e)| {
                    e.response
                        .map(|s| json!({"path":path,"response":sample(&s)}))
                })
                .collect();
            println!("{:#}", Value::Array(fixtures));
        }
        Command::Test {
            report,
            fixtures,
            require_all,
        } => return test_suite(routes(&report)?, &fixtures, require_all),
        Command::Docs { report } => {
            println!(
                "# API reference\n\nInferred from observations. Query frequency does not imply a requirement."
            );
            for (path, e) in routes(&report)? {
                let codes = e
                    .statuses
                    .iter()
                    .map(u16::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                println!("\n## `GET {}`\n\nHTTP {codes}\n", escape(&path));
                for p in e.query {
                    println!(
                        "- Query `{}` ({})",
                        escape(&p.name),
                        if p.always_sent {
                            "always sent"
                        } else {
                            "sometimes sent"
                        }
                    )
                }
                if let Some(s) = e.response {
                    describe(&s, "Response", 0)
                }
            }
        }
        Command::Diff {
            before,
            after,
            fail_on_any,
        } => {
            let mut changes = Changes::default();
            changes.compare(routes(&before)?, routes(&after)?);
            println!(
                "{:#}",
                json!({"breaking":changes.breaking,"other":changes.other})
            );
            return Ok(changes.breaking.is_empty() && (!fail_on_any || changes.other.is_empty()));
        }
        Command::Verify {
            report,
            path,
            response,
        } => {
            let endpoints = routes(&report)?;
            let schema = endpoints
                .get(&path)
                .and_then(|e| e.response.as_ref())
                .ok_or("no response schema for this path")?;
            let mut errors = vec![];
            verify(schema, &read(&response)?, "$", &mut errors);
            println!("{:#}", json!({"errors":errors,"valid":errors.is_empty()}));
            return Ok(errors.is_empty());
        }
    }
    Ok(true)
}
pub fn run(cmd: Command) -> ExitCode {
    match execute(cmd) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("stint contract: {e}");
            ExitCode::from(2)
        }
    }
}
