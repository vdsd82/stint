//! Local JSON endpoints. Each request owns a tab unless an explicit session
//! is provided. Batches do not share cookies or run user actions.
use crate::{mcp, query, render, tab::Tab};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    time::Duration,
};
use tokio::runtime::Handle;

const FORMATS: &[&str] = &[
    "text", "html", "markdown", "links", "metadata", "tables", "snapshot", "images", "headings",
    "jsonld", "products", "article", "map", "png", "jpeg", "pdf",
];
const MAX_OUTPUT: usize = 16 * 1024 * 1024;
const MAX_BATCH: usize = 20;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Field {
    selector: Option<String>,
    attribute: Option<String>,
    #[serde(default)]
    all: bool,
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct Request {
    html: Option<String>,
    url: Option<String>,
    urls: Vec<String>,
    session: Option<String>,
    formats: Vec<String>,
    fields: BTreeMap<String, Field>,
    rows: Option<String>,
    limit: Option<usize>,
    viewport: Option<[u32; 2]>,
    settle: u64,
    actions: Vec<Value>,
    previous: Option<Value>,
}

fn validate_url(raw: &str) -> Result<(), String> {
    let url = url::Url::parse(raw).map_err(|_| "Invalid URL")?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("Expected an HTTP(S) URL without embedded credentials".into());
    }
    Ok(())
}

impl Request {
    fn validate(&mut self, route: &str) -> Result<(), String> {
        if route == "parse" {
            if self.html.is_none()
                || self.url.is_some()
                || !self.urls.is_empty()
                || self.session.is_some()
                || !self.actions.is_empty()
                || self.viewport.is_some()
                || self.settle != 0
                || self
                    .formats
                    .iter()
                    .any(|f| matches!(f.as_str(), "png" | "jpeg" | "pdf" | "snapshot" | "map"))
            {
                return Err("parse requires html and supports static extraction only".into());
            }
        } else if self.html.is_some() {
            return Err("Use /v1/parse for supplied HTML".into());
        }
        if let Some(url) = &self.url {
            validate_url(url)?
        }
        if route == "batch/scrape" {
            if self.urls.is_empty()
                || self.urls.len() > MAX_BATCH
                || self.session.is_some()
                || self.url.is_some()
                || !self.actions.is_empty()
                || self.previous.is_some()
            {
                return Err("Provide 1..20 urls without session, url, previous or actions".into());
            }
        } else if !self.urls.is_empty()
            || (self.url.is_none() && self.session.is_none() && self.html.is_none())
        {
            return Err("Provide a url or an open session".into());
        }
        if self.settle > 5000
            || self.actions.len() > 10
            || self.fields.len() > 64
            || !(1..=1000).contains(&self.limit.unwrap_or(100))
        {
            return Err("Limits: settle 5000 ms, 10 actions, 64 fields, limit 1..1000".into());
        }
        if self
            .viewport
            .is_some_and(|v| v.iter().any(|n| !(1..=4096).contains(n)))
        {
            return Err("Viewport dimensions must be 1..4096".into());
        }
        if self.viewport.is_some() && self.url.is_none() && self.urls.is_empty() {
            return Err("Set viewport when loading a URL".into());
        }
        if self.rows.is_some() && self.fields.is_empty()
            || route == "extract" && self.fields.is_empty()
        {
            return Err("Supply a nonempty fields object".into());
        }
        if self.previous.as_ref().is_some_and(|v| !v.is_object()) {
            return Err("previous must be a prior data object".into());
        }
        for action in &self.actions {
            if !matches!(action["name"].as_str(), Some("click" | "fill" | "wait_for"))
                || !action["arguments"]["selector"].is_string()
            {
                return Err("Use click, fill or wait_for with arguments.selector".into());
            }
        }
        let forced = match route {
            "content" => Some("html"),
            "screenshot" => Some("png"),
            "pdf" => Some("pdf"),
            "map" => Some("map"),
            "markdown" => Some("markdown"),
            "links" => Some("links"),
            _ => None,
        };
        if let Some(format) = forced {
            if !self.formats.is_empty() {
                return Err("Use /v1/scrape to choose formats".into());
            }
            self.formats.push(format.into());
        }
        if self.formats.is_empty() && self.fields.is_empty() {
            self.formats.push("markdown".into())
        }
        for f in &self.formats {
            if !FORMATS.contains(&f.as_str()) {
                return Err(format!("Unknown format: {f}"));
            }
        }
        self.formats.sort();
        self.formats.dedup();
        Ok(())
    }

    fn page(&self, tab: &mut Tab, url: Option<&str>) -> Result<Value, String> {
        if let Some(html) = &self.html {
            tab.load("about:blank")?;
            query::evaluate(
                tab,
                format!(
                    "globalThis.__parsed = new DOMParser().parseFromString({}, 'text/html'); true",
                    json!(html)
                ),
            )?;
        } else if let Some(url) = url {
            validate_url(url)?;
            if let Some([w, h]) = self.viewport {
                tab.size = (w, h)
            }
            tab.settle = Duration::from_millis(self.settle);
            tab.load(url)?;
        } else if tab.url.is_empty() {
            return Err("Load a URL in this session first".into());
        } else if self.settle > 0 {
            let time = Duration::from_millis(self.settle);
            tab.run(move |p| p.wait(time))?;
        }
        for action in &self.actions {
            mcp::call(tab, action)?;
        }
        let evaluate = |source: String| {
            if self.html.is_some() {
                query::evaluate(
                    tab,
                    format!("((document)=>({source}))(globalThis.__parsed)"),
                )
            } else {
                query::evaluate(tab, source)
            }
        };
        let custom = self.formats.iter().any(|f| {
            matches!(
                f.as_str(),
                "images" | "headings" | "jsonld" | "products" | "article" | "map"
            )
        });
        let mut data = if custom || !self.fields.is_empty() {
            let options = json!({"fields":self.fields.iter().collect::<Vec<_>>(),"rows":self.rows,
                "limit":self.limit.unwrap_or(100),"formats":self.formats});
            evaluate(format!("({})({})", include_str!("extract.js"), options))?
        } else {
            json!({})
        };
        if !data.is_object() {
            return Err("Invalid extraction result".into());
        }
        for format in &self.formats {
            let key = format.as_str();
            data[key] = match key {
                "text" if self.html.is_some() => Value::String(stint_dom::to_text(
                    &stint_dom::parse_html(self.html.as_ref().unwrap().as_bytes()).document,
                    None,
                )),
                "html" if self.html.is_some() => {
                    evaluate("document.documentElement.outerHTML".into())?
                }
                "links" | "tables" | "metadata" | "markdown" if self.html.is_some() => evaluate(
                    format!("({})({}, null)", include_str!("query.js"), json!(key)),
                )?,
                "png" | "jpeg" | "pdf" => Value::String(
                    String::from_utf8(render::snapshot(tab, key, true, tab.size, self.settle > 0)?)
                        .map_err(|e| e.to_string())?,
                ),
                "text" | "html" | "markdown" => Value::String(query::read(tab, key, None)?),
                "links" | "tables" | "metadata" | "snapshot" => {
                    serde_json::from_str(&query::read(tab, key, None)?)
                        .map_err(|e| format!("Invalid {key}: {e}"))?
                }
                _ => continue,
            };
        }
        let mut result = if self.html.is_some() {
            json!({})
        } else {
            json!({"status":tab.status,"url":tab.url})
        };
        if let Some(previous) = &self.previous {
            let changes: Vec<_> = data
                .as_object()
                .unwrap()
                .iter()
                .filter(|(k, v)| previous.get(k) != Some(v))
                .map(|(k, _)| k)
                .collect();
            result["changed"] = json!(changes);
        }
        result["data"] = data;
        Ok(result)
    }
}

fn execute(
    io: &Handle,
    sessions: &mut HashMap<String, Tab>,
    route: &str,
    data: Value,
) -> Result<Value, String> {
    let mut req: Request = serde_json::from_value(data).map_err(|e| e.to_string())?;
    req.validate(route)?;
    if route == "batch/scrape" {
        let mut remaining = MAX_OUTPUT;
        let mut items = vec![];
        for url in &req.urls {
            let item = match req.page(&mut Tab::new(io, Default::default()), Some(url)) {
                Ok(value) => value,
                Err(error) => json!({"error":error}),
            };
            remaining = remaining
                .checked_sub(item.to_string().len())
                .ok_or("Batch response exceeds 16 MiB")?;
            items.push(item);
        }
        return Ok(json!({"results":items}));
    }
    let mut fresh;
    let tab = if let Some(id) = &req.session {
        sessions.get_mut(id).ok_or("Unknown session")?
    } else {
        fresh = Tab::new(io, Default::default());
        &mut fresh
    };
    let result = req.page(tab, req.url.as_deref())?;
    if result.to_string().len() > MAX_OUTPUT {
        return Err("Response exceeds 16 MiB".into());
    }
    Ok(result)
}

pub fn dispatch(
    io: &Handle,
    sessions: &mut HashMap<String, Tab>,
    method: &str,
    route: &str,
    data: Value,
) -> (u16, Value) {
    let missing = || (404, json!({"error":"Unknown endpoint or session"}));
    let wrong = || (405, json!({"error":"Method not allowed"}));
    match route {
        "health" if method == "GET" => (
            200,
            json!({"version":stint_core::VERSION,"formats":FORMATS,"maxBatch":MAX_BATCH}),
        ),
        "health" => wrong(),
        "sessions" if method == "POST" => {
            if sessions.len() >= 16 {
                return (429, json!({"error":"Close an unused session first"}));
            }
            let id = crate::http::session_id();
            sessions.insert(id.clone(), Tab::new(io, Default::default()));
            (200, json!({"session":id}))
        }
        "sessions" => wrong(),
        key if key.starts_with("sessions/") => {
            let id = &key["sessions/".len()..];
            if method != "DELETE" {
                return wrong();
            }
            if sessions.remove(id).is_some() {
                (204, Value::Null)
            } else {
                missing()
            }
        }
        "parse" | "scrape" | "batch/scrape" | "content" | "links" | "extract" | "markdown"
        | "pdf" | "screenshot" | "map" => {
            if method != "POST" {
                return wrong();
            }
            match execute(io, sessions, route, data) {
                Ok(v) => (200, v),
                Err(message) => (400, json!({"error":message})),
            }
        }
        _ => missing(),
    }
}
