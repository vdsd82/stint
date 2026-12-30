//! `stint api`: describe the GET endpoints a page used, and write a client.
//!
//! Reports and clients name parameters and structure. They never hold the
//! values a page sent or received.
use std::collections::{BTreeMap, BTreeSet};
use std::process::ExitCode;
use std::time::Duration;

use clap::Args;
use serde_json::{Value, json};
use stint_core::resources::{ApiCall, Private};
use stint_core::shape::{Kind, Shape, is_id};
use stint_core::{LoadState, Options, Stylesheets, loader::Batch};
use stint_net::{Client, ClientOptions, Destination, Identity, Request};

use crate::sdk::Language;

#[derive(Args)]
pub struct Api {
    /// Pages of one site to observe, one after the other.
    #[arg(required = true)]
    urls: Vec<String>,
    /// Write a client here: .mjs, .js, .ts or .py. Never overwrites a file.
    #[arg(short, long, value_name = "NEW.py")]
    output: Option<std::path::PathBuf>,
    /// Request each endpoint once more, without the page's cookies, and
    /// compare the answer's structure.
    #[arg(long)]
    check: bool,
    /// Send a header with every request, as `Name: value`.
    #[arg(long = "header", value_name = "NAME: VALUE")]
    headers: Vec<String>,
    /// How long a whole load may take.
    #[arg(long, value_name = "SECS", default_value_t = 30.0)]
    timeout: f64,
    /// Keep running each page's timers for this long after it has loaded.
    #[arg(long, value_name = "MS", default_value_t = 1000)]
    settle: u64,
}

pub enum Segment {
    Literal(String),
    /// A part that looked like an identifier, by the name given to it.
    Param(String),
}

/// Calls to one path, with identifiers taken as parameters.
pub struct Endpoint {
    pub path: Vec<Segment>,
    /// Query parameters, and whether every call sent them.
    pub query: BTreeMap<String, bool>,
    pub calls: usize,
    pub statuses: BTreeSet<u16>,
    pub mime: String,
    pub shape: Option<Shape>,
    /// A successful request to repeat.
    sample: Option<Private>,
}

impl Endpoint {
    pub fn template(&self) -> String {
        template(&self.path)
    }

    /// Whether any call succeeded.
    pub fn works(&self) -> bool {
        self.sample.is_some()
    }

    fn describe(&self) -> Value {
        let query: Vec<_> = self
            .query
            .iter()
            .map(|(name, always)| json!({"name":name,"always_sent":always}))
            .collect();
        json!({
            "method": "GET",
            "path": self.template(),
            "query": query,
            "calls": self.calls,
            "statuses": self.statuses,
            "mime": self.mime,
            "response": self.shape.as_ref().map(schema),
        })
    }
}

fn template(path: &[Segment]) -> String {
    path.iter()
        .map(|segment| match segment {
            Segment::Literal(text) => format!("/{text}"),
            Segment::Param(name) => format!("/{{{name}}}"),
        })
        .collect()
}

/// Split a path and name its identifiers after what comes before them:
/// `/users/42` is `/users/{user_id}`.
fn segments(path: &str) -> Vec<Segment> {
    let mut names = BTreeSet::new();
    let mut before = "";
    path.strip_prefix('/')
        .unwrap_or(path)
        .split('/')
        .map(|text| {
            if !is_id(text) {
                before = text;
                return Segment::Literal(text.to_owned());
            }
            let words = crate::sdk::words(before).join("_");
            let noun = match words.strip_suffix("ies") {
                Some(stem) => format!("{stem}y"),
                None if words.ends_with("ss") => words,
                None => words.strip_suffix('s').unwrap_or(&words).to_owned(),
            };
            before = "";
            let base = match noun.chars().next() {
                None => "id".to_owned(),
                Some(c) if c.is_ascii_digit() => format!("n{noun}_id"),
                Some(_) => format!("{noun}_id"),
            };
            let mut name = base.clone();
            let mut n = 1;
            while !names.insert(name.clone()) {
                n += 1;
                name = format!("{base}{n}");
            }
            Segment::Param(name)
        })
        .collect()
}

/// Group calls into endpoints, sorted by path.
pub fn endpoints<'a>(calls: impl IntoIterator<Item = &'a ApiCall>) -> Vec<Endpoint> {
    let mut found: BTreeMap<String, Endpoint> = BTreeMap::new();
    for call in calls {
        let path = segments(&call.path);
        let endpoint = found.entry(template(&path)).or_insert_with(|| Endpoint {
            path,
            query: call.query.iter().map(|name| (name.clone(), true)).collect(),
            calls: 0,
            statuses: BTreeSet::new(),
            mime: String::new(),
            shape: None,
            sample: None,
        });
        for (name, always) in &mut endpoint.query {
            *always &= call.query.contains(name);
        }
        for name in &call.query {
            endpoint.query.entry(name.clone()).or_insert(false);
        }
        endpoint.calls += 1;
        endpoint.statuses.insert(call.status);
        if (200..300).contains(&call.status) {
            if endpoint.sample.is_none() {
                endpoint.mime.clone_from(&call.mime);
                endpoint.sample = Some(call.url.clone());
            }
            if let Some(shape) = call.shape.clone() {
                endpoint.shape = Some(match endpoint.shape.take() {
                    Some(known) => known.merge(shape),
                    None => shape,
                });
            }
        }
    }
    found.into_values().collect()
}

pub fn report(endpoints: &[Endpoint]) -> Value {
    json!({"endpoints": endpoints.iter().map(Endpoint::describe).collect::<Vec<_>>()})
}

/// A shape as JSON Schema.
fn schema(shape: &Shape) -> Value {
    let mut out = match &shape.kind {
        Kind::Unknown if shape.nullable => return json!({"type":"null"}),
        Kind::Unknown | Kind::Mixed => return json!({}),
        Kind::Bool => json!({"type":"boolean"}),
        Kind::Integer => json!({"type":"integer"}),
        Kind::Number => json!({"type":"number"}),
        Kind::String => json!({"type":"string"}),
        Kind::Array(item) => json!({"type":"array","items":schema(item)}),
        Kind::Map(value) => json!({"type":"object","additionalProperties":schema(value)}),
        Kind::Object(fields) => {
            let properties: BTreeMap<_, _> =
                fields.iter().map(|(k, f)| (k, schema(&f.shape))).collect();
            let required: Vec<_> = fields
                .iter()
                .filter(|(_, f)| !f.optional)
                .map(|(k, _)| k)
                .collect();
            json!({"type":"object","properties":properties,"required":required})
        }
    };
    if shape.nullable {
        out["type"] = json!([out["type"], "null"]);
    }
    out
}

/// Repeat one request and say what differs from what the page got.
async fn check(client: &Client, endpoint: &Endpoint, limit: usize) -> Result<(), String> {
    let Some(Private(url)) = &endpoint.sample else {
        return Err("no successful request to repeat".into());
    };
    let request = Request::new(url.as_str(), Destination::Fetch);
    // The error could quote the address, and with it the query's values.
    let response = client
        .send(&request)
        .await
        .map_err(|_| "the request failed")?;
    if !response.is_ok() {
        return Err(format!("HTTP {}", response.status()));
    }
    let body = response
        .bytes(Some(limit))
        .await
        .map_err(|_| "the answer could not be read")?;
    let Some(known) = &endpoint.shape else {
        return Ok(());
    };
    let shape =
        Shape::parse(&String::from_utf8_lossy(&body)).ok_or("the answer is no longer JSON")?;
    if known.kind == Kind::Unknown || shape.kind == Kind::Unknown {
        return Ok(());
    }
    if let (Kind::Object(known), Kind::Object(now)) = (&known.kind, &shape.kind) {
        let missing: Vec<_> = known
            .iter()
            .filter(|(key, field)| !field.optional && !now.contains_key(*key))
            .map(|(key, _)| key.as_str())
            .collect();
        if !missing.is_empty() {
            return Err(format!("missing fields: {}", missing.join(", ")));
        }
    } else if std::mem::discriminant(&known.kind) != std::mem::discriminant(&shape.kind) {
        return Err("the answer has another structure".into());
    }
    Ok(())
}

pub fn run(args: &Api) -> ExitCode {
    match observe(args) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("stint: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Whether everything asked for went well.
fn observe(args: &Api) -> Result<bool, String> {
    if !args.timeout.is_finite() || args.timeout <= 0.0 {
        return Err("--timeout must be more than zero seconds".into());
    }
    let output = match &args.output {
        None => None,
        Some(path) if path.exists() => {
            return Err(format!("{}: the file exists", path.display()));
        }
        Some(path) => Some((path, Language::of(path)?)),
    };
    let mut identity = Identity::honest();
    identity.extra_headers = crate::fetch::headers(&args.headers)?;
    let mut options = Options::default().with_identity(identity);
    options.trace_api = true;
    options.stylesheets = Stylesheets::Skip;
    options.storage = Some(Default::default());
    options.settle = Duration::from_millis(args.settle);
    options.budget.timeout = Duration::from_secs_f64(args.timeout);

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let batch = Batch::new(runtime.handle(), &options);
    let mut origin = None;
    let mut calls = Vec::new();
    for url in &args.urls {
        let outcome = batch.load(url);
        if outcome.state == LoadState::Failed {
            return Err(format!("{url}: {}", outcome.error.unwrap_or_default()));
        }
        if outcome.challenge {
            return Err(format!(
                "{url}: browser verification required. Use an authorized browser session or official API."
            ));
        }
        if let Some(error) = &outcome.error {
            eprintln!("stint: {url}: {error}");
        }
        let here = url::Url::parse(&outcome.url)
            .map_err(|e| format!("{url}: {e}"))?
            .origin();
        if origin.get_or_insert_with(|| here.clone()) != &here {
            return Err(format!("{url}: every page must be of one origin"));
        }
        calls.extend(outcome.api_calls);
    }
    let endpoints = endpoints(&calls);
    let mut report = report(&endpoints);
    let mut good = true;
    if args.check {
        let client = Client::new(
            options.identity.clone(),
            &ClientOptions {
                cookies: false,
                timeout: Some(Duration::from_secs(10)),
                ..options.network.clone()
            },
        )
        .map_err(|e| e.to_string())?;
        for (i, endpoint) in endpoints.iter().enumerate().filter(|(_, e)| e.works()) {
            let limit = options.budget.max_bytes;
            let result = runtime.block_on(check(&client, endpoint, limit));
            if let Err(why) = &result {
                eprintln!("stint: check: {}: {why}", endpoint.template());
                good = false;
            }
            report["endpoints"][i]["check"] = json!(result.err().unwrap_or_else(|| "ok".into()));
        }
    }
    println!("{report:#}");
    if endpoints.is_empty() {
        eprintln!(
            "stint: no requests seen. Stint sees same-origin GET requests; `stint fetch --console` \
             shows script errors and requests it does not support, and a longer --settle waits for later ones"
        );
    }
    if let Some((path, language)) = output {
        let source = crate::sdk::generate(&endpoints, language)?;
        std::fs::File::create_new(path)
            .and_then(|mut file| std::io::Write::write_all(&mut file, source.as_bytes()))
            .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(good)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_become_named_parameters() {
        for (path, expected) in [
            ("/users/42/orders/7", "/users/{user_id}/orders/{order_id}"),
            ("/categories/1/2", "/categories/{category_id}/{id}"),
            ("/users/1/users/2", "/users/{user_id}/users/{user_id2}"),
            ("/2fa/9", "/2fa/{n2fa_id}"),
            ("/api/v1/items.json", "/api/v1/items.json"),
            ("/", "/"),
        ] {
            assert_eq!(template(&segments(path)), expected);
        }
    }
}
