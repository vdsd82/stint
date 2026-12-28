//! Write a client for observed endpoints in JavaScript, TypeScript or Python.
//!
//! Paths, parameters and field names come from the site, so they reach the
//! source only as JSON string literals, which all three languages read, or
//! as names rebuilt from ASCII letters and digits.
use std::collections::BTreeSet;
use std::fmt::Write;
use std::path::Path;

use stint_core::shape::{Kind, Shape};

use crate::api::{Endpoint, Segment};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Language {
    JavaScript,
    TypeScript,
    Python,
}

impl Language {
    pub fn of(path: &Path) -> Result<Self, String> {
        match path.extension().and_then(|e| e.to_str()) {
            Some("js" | "mjs") => Ok(Self::JavaScript),
            Some("ts" | "mts") => Ok(Self::TypeScript),
            Some("py") => Ok(Self::Python),
            _ => Err(format!(
                "{}: a client ends in .mjs, .js, .ts or .py",
                path.display()
            )),
        }
    }

    pub fn named(name: &str) -> Result<Self, String> {
        match name {
            "javascript" => Ok(Self::JavaScript),
            "typescript" => Ok(Self::TypeScript),
            "python" => Ok(Self::Python),
            _ => Err("language must be javascript, typescript or python".into()),
        }
    }
}

const JS: &str = r#"
function part(value) {
  const text = String(value);
  if (["", ".", ".."].includes(text)) throw new TypeError("Invalid path parameter");
  return encodeURIComponent(text);
}

export class Client {
  #origin;
  #headers;
  /** `base` is the site's origin. Pass any authorization in `headers`. */
  constructor(base, {headers = {}} = {}) {
    this.#origin = new URL(base).origin;
    this.#headers = headers;
  }

  async #get(path, query) {
    const url = new URL(this.#origin + path);
    for (const [name, value] of Object.entries(query))
      for (const item of [value].flat())
        if (item != null) url.searchParams.append(name, String(item));
    const response = await fetch(url, {headers: this.#headers, redirect: "error", credentials: "omit"});
    if (!response.ok) throw new Error("HTTP " + response.status);
    return response.headers.get("content-type")?.includes("json") ? response.json() : response.text();
  }
"#;

const PYTHON: &str = r#"
class _NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, *args):
        return None


def _part(value: object) -> str:
    text = str(value)
    if text in ("", ".", ".."):
        raise ValueError("Invalid path parameter")
    return quote(text, safe="")


class Client:
    """`base` is the site's origin. Pass any authorization in `headers`."""

    def __init__(self, base: str, headers: dict[str, str] | None = None, timeout: float = 30):
        parts = urlsplit(base)
        if parts.scheme not in ("http", "https") or not parts.netloc:
            raise ValueError("base must be an HTTP or HTTPS origin")
        self._origin = f"{parts.scheme}://{parts.netloc}"
        self._headers = headers or {}
        self._timeout = timeout
        self._opener = build_opener(_NoRedirect)

    def _get(self, path: str, query: Mapping[str, Any] | None) -> Any:
        sent = {name: value for name, value in (query or {}).items() if value is not None}
        url = self._origin + path + ("?" + urlencode(sent, doseq=True) if sent else "")
        with self._opener.open(Request(url, headers=self._headers), timeout=self._timeout) as response:
            text = response.read().decode(response.headers.get_content_charset() or "utf-8")
            return json.loads(text) if "json" in response.headers.get_content_type() else text
"#;

/// The ASCII words of a name, in lower case.
pub fn words(text: &str) -> Vec<String> {
    let mut words = vec![String::new()];
    let mut lower = false;
    for c in text.chars() {
        if !c.is_ascii_alphanumeric() || (c.is_ascii_uppercase() && lower) {
            words.push(String::new());
        }
        if c.is_ascii_alphanumeric() {
            words.last_mut().unwrap().push(c.to_ascii_lowercase());
        }
        lower = c.is_ascii_lowercase();
    }
    words.retain(|word| !word.is_empty());
    words
}

fn pascal(words: &[String]) -> String {
    words
        .iter()
        .map(|word| word[..1].to_ascii_uppercase() + &word[1..])
        .collect()
}

fn camel(words: &[String]) -> String {
    words[..1].concat() + &pascal(&words[1..])
}

fn literal(text: &str) -> String {
    serde_json::Value::from(text).to_string()
}

/// `get users orders`, without prefixes such as `api/v1`.
fn method(endpoint: &Endpoint) -> Vec<String> {
    let mut name = vec!["get".to_owned()];
    let mut by_id = false;
    for segment in &endpoint.path {
        by_id = matches!(segment, Segment::Param(_));
        if let Segment::Literal(text) = segment {
            let version = text
                .strip_prefix('v')
                .is_some_and(|v| v.parse::<u8>().is_ok());
            if name.len() > 1 || !(version || text == "api") {
                name.extend(words(text.strip_suffix(".json").unwrap_or(text)));
            }
        }
    }
    if name.len() == 1 && !by_id {
        name.push("root".into());
    }
    if by_id {
        name.extend(["by".into(), "id".into()]);
    }
    name
}

/// The path as an expression: literals joined with escaped parameters.
fn path(endpoint: &Endpoint, param: impl Fn(&str) -> String) -> String {
    let mut parts = Vec::new();
    let mut text = String::new();
    for segment in &endpoint.path {
        text.push('/');
        match segment {
            Segment::Literal(literal) => text.push_str(literal),
            Segment::Param(name) => {
                parts.push(literal(&text));
                parts.push(param(name));
                text.clear();
            }
        }
    }
    if !text.is_empty() {
        parts.push(literal(&text));
    }
    parts.join(" + ")
}

fn typescript(shape: &Shape) -> String {
    let kind = match &shape.kind {
        Kind::Unknown if shape.nullable => return "null".into(),
        Kind::Unknown | Kind::Mixed => return "unknown".into(),
        Kind::Bool => "boolean".into(),
        Kind::Integer | Kind::Number => "number".into(),
        Kind::String => "string".into(),
        Kind::Array(item) => format!("Array<{}>", typescript(item)),
        Kind::Map(value) => format!("Record<string, {}>", typescript(value)),
        Kind::Object(fields) => {
            let fields: Vec<_> = fields
                .iter()
                .map(|(name, field)| {
                    let mark = if field.optional { "?" } else { "" };
                    format!("{}{mark}: {}", literal(name), typescript(&field.shape))
                })
                .collect();
            format!("{{{}}}", fields.join("; "))
        }
    };
    if shape.nullable {
        kind + " | null"
    } else {
        kind
    }
}

/// Python types. Records are declared in `types`, each under its own name.
struct Python {
    types: String,
    names: BTreeSet<String>,
}

impl Python {
    fn of(&mut self, shape: &Shape, name: &str) -> String {
        let kind = match &shape.kind {
            Kind::Unknown if shape.nullable => return "None".into(),
            Kind::Unknown | Kind::Mixed => return "Any".into(),
            Kind::Bool => "bool".into(),
            Kind::Integer => "int".into(),
            Kind::Number => "float".into(),
            Kind::String => "str".into(),
            Kind::Array(item) => format!("list[{}]", self.of(item, &format!("{name}Item"))),
            Kind::Map(value) => format!("dict[str, {}]", self.of(value, &format!("{name}Value"))),
            Kind::Object(fields) => {
                let mut lines = String::new();
                for (key, field) in fields {
                    let inner = self.of(&field.shape, &(name.to_owned() + &pascal(&words(key))));
                    let inner = if field.optional {
                        format!("NotRequired[{inner}]")
                    } else {
                        inner
                    };
                    let _ = writeln!(lines, "        {}: {inner},", literal(key));
                }
                let name = unique(&mut self.names, name);
                let _ = writeln!(
                    self.types,
                    "    {name} = TypedDict(\"{name}\", {{\n{lines}    }})"
                );
                name
            }
        };
        if shape.nullable {
            kind + " | None"
        } else {
            kind
        }
    }
}

fn unique(taken: &mut BTreeSet<String>, name: &str) -> String {
    let mut found = name.to_owned();
    let mut n = 1;
    while !taken.insert(found.clone()) {
        n += 1;
        found = format!("{name}{n}");
    }
    found
}

/// A client with one method for each endpoint that answered.
pub fn generate(endpoints: &[Endpoint], language: Language) -> Result<String, String> {
    let endpoints: Vec<_> = endpoints.iter().filter(|e| e.works()).collect();
    if endpoints.is_empty() {
        return Err("no successful API requests to export".into());
    }
    Ok(match language {
        Language::Python => python(&endpoints),
        _ => javascript(&endpoints, language == Language::TypeScript),
    })
}

fn javascript(endpoints: &[&Endpoint], typed: bool) -> String {
    let mut types = String::new();
    let mut methods = String::new();
    let mut names = BTreeSet::new();
    for endpoint in endpoints {
        let name = unique(&mut names, &camel(&method(endpoint)));
        let id = |param: &str| camel(&words(param));
        let mut params: Vec<String> = Vec::new();
        for segment in &endpoint.path {
            if let Segment::Param(param) = segment {
                params.push(id(param) + if typed { ": string | number" } else { "" });
            }
        }
        let mut result = String::new();
        if typed {
            let answer = name[..1].to_ascii_uppercase() + &name[1..];
            let shape = match &endpoint.shape {
                Some(shape) => typescript(shape),
                None if endpoint.mime.contains("json") => "unknown".into(),
                None => "string".into(),
            };
            let _ = writeln!(types, "export type {answer} = {shape};");
            result = format!(": Promise<{answer}>");
            let fields: Vec<_> = endpoint
                .query
                .keys()
                .map(|name| format!("{}?: Query", literal(name)))
                .collect();
            params.push(format!("query: {{{}}} = {{}}", fields.join("; ")));
        } else {
            params.push("query = {}".into());
        }
        let known: Vec<_> = endpoint.query.keys().map(|name| literal(name)).collect();
        let _ = write!(
            methods,
            "\n  // GET {}{}\n  {name}({}){result} {{\n    return this.#get({}, query);\n  }}\n",
            endpoint.template(),
            if known.is_empty() {
                String::new()
            } else {
                format!(" with {}", known.join(", "))
            },
            params.join(", "),
            path(endpoint, |param| format!("part({})", id(param))),
        );
    }
    let mut runtime = JS.to_owned();
    if typed {
        types.insert_str(
            0,
            "type Scalar = string | number | boolean | null;\ntype Query = Scalar | Scalar[];\n\n",
        );
        for (plain, with_type) in [
            ("part(value)", "part(value: string | number): string"),
            ("#origin;", "#origin: string;"),
            ("#headers;", "#headers: Record<string, string>;"),
            (
                "constructor(base, {headers = {}} = {})",
                "constructor(base: string, {headers = {}}: {headers?: Record<string, string>} = {})",
            ),
            (
                "#get(path, query)",
                "#get(path: string, query: Record<string, Query | undefined>): Promise<any>",
            ),
        ] {
            runtime = runtime.replacen(plain, with_type, 1);
        }
        types.insert(0, '\n');
    }
    format!("// Generated by Stint. Review it before use.\n{types}{runtime}{methods}}}\n")
}

fn python(endpoints: &[&Endpoint]) -> String {
    let mut types = Python {
        types: String::new(),
        names: BTreeSet::new(),
    };
    let mut methods = String::new();
    let mut names = BTreeSet::new();
    for endpoint in endpoints {
        let words = method(endpoint);
        let name = unique(&mut names, &words.join("_"));
        let result = match &endpoint.shape {
            Some(shape) => types.of(shape, &pascal(&words)),
            None if endpoint.mime.contains("json") => "Any".into(),
            None => "str".into(),
        };
        let mut params = vec!["self".to_owned()];
        for segment in &endpoint.path {
            if let Segment::Param(param) = segment {
                params.push(format!("{param}: str | int"));
            }
        }
        params.push("query: Mapping[str, Any] | None = None".into());
        let known: Vec<_> = endpoint.query.keys().map(|name| literal(name)).collect();
        let _ = write!(
            methods,
            "\n    # GET {}{}\n    def {name}({}) -> {result}:\n        return self._get({}, query)\n",
            endpoint.template(),
            if known.is_empty() {
                String::new()
            } else {
                format!(" with {}", known.join(", "))
            },
            params.join(", "),
            path(endpoint, |param| format!("_part({param})")),
        );
    }
    let types = if types.types.is_empty() {
        String::new()
    } else {
        format!(
            "\nif TYPE_CHECKING:\n    from typing import NotRequired, TypedDict\n\n{}",
            types.types
        )
    };
    format!(
        "# Generated by Stint. Review it before use.\nfrom __future__ import annotations\n\n\
         import json\nfrom typing import TYPE_CHECKING, Any, Mapping\n\
         from urllib.parse import quote, urlencode, urlsplit\n\
         from urllib.request import HTTPRedirectHandler, Request, build_opener\n{types}\n{PYTHON}{methods}"
    )
}
