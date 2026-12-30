//! What is amiss with a page: how it is found, who can use it, what it
//! costs to load, and what its server leaves open.
use crate::{query, tab::Tab};
use clap::Args;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    process::ExitCode,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
};
use stint_net::Recording;
use tokio::runtime::Handle;

/// The most links whose ends are looked at, and at once.
const MAX_LINKS: usize = 200;
const LINK_WORKERS: usize = 8;
/// The most elements a finding names.
const MAX_ABOUT: usize = 5;

#[derive(Args, Clone, Debug)]
#[group(skip)]
pub struct Audit {
    pub url: String,

    /// Print the report as JSON.
    #[arg(long)]
    pub json: bool,

    /// Follow each link of the page, up to 200, and name the broken ones.
    #[arg(long)]
    pub links: bool,

    /// Exit with 1 when there is a finding as bad as this or worse.
    #[arg(long, value_name = "SEVERITY", value_parser = ["error", "warning", "notice"])]
    pub fail_on: Option<String>,

    /// Keep running the page's timers for this long after it has loaded.
    #[arg(long, value_name = "MS", default_value_t = 1000)]
    pub settle: u64,
}

/// What a client chooses about it.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Choice {
    pub links: bool,
}

fn header<'a>(message: &'a Value, wanted: &str) -> Option<&'a str> {
    let mut list = message["headers"].as_array()?.iter();
    let found = list.find(|h| {
        h["name"]
            .as_str()
            .is_some_and(|name| name.eq_ignore_ascii_case(wanted))
    })?;
    found["value"].as_str()
}

fn finding(area: &str, severity: &str, rule: &str, message: String, about: Vec<String>) -> Value {
    json!({"area":area,"severity":severity,"rule":rule,"message":message,
        "count":about.len().max(1),"about":about.into_iter().take(MAX_ABOUT).collect::<Vec<_>>()})
}

/// What the requests of the page's load say of it.
fn traffic(har: &Value, url: &str, findings: &mut Vec<Value>) -> Value {
    let empty = Vec::new();
    let entries = har["log"]["entries"].as_array().unwrap_or(&empty);
    let of = |entry: &Value| entry["request"]["url"].as_str().unwrap_or("").to_owned();
    let mut kinds = serde_json::Map::new();
    let (mut bytes, mut slow, mut large) = (0, Vec::new(), Vec::new());
    let (mut failed, mut unkept) = (Vec::new(), Vec::new());
    for entry in entries {
        let response = &entry["response"];
        let status = response["status"].as_u64().unwrap_or(0);
        let size = response["content"]["size"].as_u64().unwrap_or(0);
        let time = entry["time"].as_f64().unwrap_or(0.0);
        let mime = header(response, "content-type").unwrap_or("");
        let mime = mime.split(';').next().unwrap_or("").trim().to_lowercase();
        let kind = match &*mime {
            "text/html" | "application/xhtml+xml" => "document",
            "text/css" => "stylesheet",
            mime if mime.contains("script") => "script",
            mime if mime.contains("json") => "data",
            mime if mime.starts_with("font/") || mime.contains("font") => "font",
            mime if mime.starts_with("image/") => "image",
            _ => "other",
        };
        let sum = kinds
            .entry(kind)
            .or_insert_with(|| json!({"requests":0,"bytes":0}));
        sum["requests"] = json!(sum["requests"].as_u64().unwrap_or(0) + 1);
        sum["bytes"] = json!(sum["bytes"].as_u64().unwrap_or(0) + size);
        bytes += size;
        slow.push((time, of(entry)));
        large.push((size, of(entry)));
        if status == 0 || status >= 400 {
            let why = match status {
                0 => response["_error"].as_str().unwrap_or("no answer").into(),
                status => status.to_string(),
            };
            failed.push(format!("{} ({why})", of(entry)));
        } else if matches!(kind, "script" | "stylesheet" | "font")
            && header(response, "cache-control").is_none()
            && header(response, "expires").is_none()
        {
            unkept.push(of(entry));
        }
    }
    let mut say = |severity: &str, rule: &str, message: String, about: Vec<String>| {
        findings.push(finding("performance", severity, rule, message, about));
    };
    if !failed.is_empty() {
        say(
            "error",
            "failed-requests",
            "Requests of the page failed".into(),
            failed,
        );
    }
    if !unkept.is_empty() {
        say(
            "notice",
            "caching",
            "Nothing says how long these may be kept".into(),
            unkept,
        );
    }
    if bytes > 3 << 20 {
        say(
            "warning",
            "weight",
            format!(
                "The page loads {:.1} MB, images left out",
                bytes as f64 / 1e6
            ),
            vec![],
        );
    }
    if entries.len() > 100 {
        say(
            "warning",
            "requests",
            format!("The page makes {} requests", entries.len()),
            vec![],
        );
    }
    let first = entries
        .iter()
        .find(|entry| entry["response"]["status"].as_u64() > Some(0));
    let waited = first.and_then(|entry| entry["timings"]["wait"].as_f64());
    if let Some(waited) = waited.filter(|waited| *waited > 800.0) {
        say(
            "warning",
            "server-time",
            format!("The server took {waited:.0} ms to answer"),
            vec![],
        );
    }
    if let Some(first) = first {
        let response = &first["response"];
        let mut say = |severity: &str, rule: &str, message: &str| {
            findings.push(finding(
                "security",
                severity,
                rule,
                message.into(),
                Vec::new(),
            ));
        };
        let plain = url::Url::parse(url)
            .is_ok_and(|url| url.scheme() == "http" && !stint_net::names_private(&url));
        if plain {
            say("error", "https", "The page came over plain HTTP");
        }
        if url.starts_with("https:") && header(response, "strict-transport-security").is_none() {
            say(
                "notice",
                "hsts",
                "No Strict-Transport-Security: a first visit may still go over HTTP",
            );
        }
        if header(response, "content-security-policy").is_none() {
            say(
                "notice",
                "csp",
                "No Content-Security-Policy limits what an injected script can do",
            );
        }
        let sniffs = header(response, "x-content-type-options");
        if !sniffs.is_some_and(|value| value.eq_ignore_ascii_case("nosniff")) {
            say(
                "notice",
                "nosniff",
                "No X-Content-Type-Options: nosniff keeps browsers from guessing types",
            );
        }
    }
    slow.sort_by(|a, b| b.0.total_cmp(&a.0));
    large.sort_by_key(|(size, _)| std::cmp::Reverse(*size));
    json!({"requests":entries.len(),"bytes":bytes,"byType":kinds,"serverMs":waited,
        "slowest":slow.iter().take(5).map(|(ms, url)| json!({"url":url,"ms":ms})).collect::<Vec<_>>(),
        "largest":large.iter().take(5).map(|(bytes, url)| json!({"url":url,"bytes":bytes})).collect::<Vec<_>>()})
}

/// Ask for each link, and answer those that lead nowhere.
fn broken(io: &Handle, tab: &Tab, links: &[String]) -> Vec<String> {
    let (next, found) = (AtomicUsize::new(0), Mutex::new(Vec::new()));
    let (session, options) = (tab.session(), &tab.options);
    std::thread::scope(|scope| {
        for _ in 0..LINK_WORKERS.min(links.len()) {
            scope.spawn(|| {
                while let Some(link) = links.get(next.fetch_add(1, Ordering::Relaxed)) {
                    // Refusals and limits are about who asks, not the link.
                    let why = match session.ask(io, options, link) {
                        Ok(answer) if matches!(answer.status(), 404 | 410 | 500..) => {
                            answer.status().to_string()
                        }
                        Ok(_) => continue,
                        Err(why) => why,
                    };
                    let mut found = found.lock().unwrap_or_else(PoisonError::into_inner);
                    found.push(format!("{link} ({why})"));
                }
            });
        }
    });
    let mut found = found.into_inner().unwrap_or_else(PoisonError::into_inner);
    found.sort();
    found
}

/// Look the open page over. `record` holds what its load asked for.
pub fn look(
    io: &Handle,
    tab: &Tab,
    record: Option<&Recording>,
    choice: Choice,
) -> Result<Value, String> {
    let mut told = query::evaluate(tab, format!("({})()", include_str!("audit.js")))?;
    let mut findings: Vec<Value> = Vec::new();
    let text = |value: &Value| value.as_str().unwrap_or("").to_owned();
    for found in told["found"].take().as_array().into_iter().flatten() {
        let about = found[4].as_array().into_iter().flatten().map(text);
        findings.push(finding(
            &text(&found[0]),
            &text(&found[1]),
            &text(&found[2]),
            text(&found[3]),
            about.collect(),
        ));
    }
    let mut report = json!({"url":tab.url,"status":tab.status,"elements":told["elements"]});
    if tab.status >= 400 {
        let message = format!("The page answers with status {}", tab.status);
        findings.push(finding("seo", "error", "status", message, Vec::new()));
    }
    if let Some(record) = record {
        report["traffic"] = traffic(&record.har(), &tab.url, &mut findings);
    }
    let said = tab.run(|page| page.console())?;
    let errors = said
        .into_iter()
        .filter(|entry| entry.level == stint_webapi::Level::Uncaught);
    let errors: Vec<String> = errors
        .map(|entry| entry.text.chars().take(200).collect())
        .collect();
    if !errors.is_empty() {
        let message = "Scripts of the page threw errors nobody caught".into();
        findings.push(finding(
            "performance",
            "warning",
            "script-errors",
            message,
            errors,
        ));
    }
    if choice.links {
        let mut links: Vec<String> =
            serde_json::from_value(told["links"].take()).unwrap_or_default();
        report["links"] = json!(links.len());
        links.truncate(MAX_LINKS);
        let broken = broken(io, tab, &links);
        if !broken.is_empty() {
            let message = "Links lead nowhere".into();
            findings.push(finding("seo", "error", "broken-links", message, broken));
        }
    }
    let rank = |finding: &Value| match finding["severity"].as_str() {
        Some("error") => 0,
        Some("warning") => 1,
        _ => 2,
    };
    findings.sort_by_key(rank);
    let count = |kind: usize| findings.iter().filter(|f| rank(f) == kind).count();
    report["errors"] = json!(count(0));
    report["warnings"] = json!(count(1));
    report["notices"] = json!(count(2));
    report["findings"] = Value::Array(findings);
    Ok(report)
}

impl Audit {
    fn report(&self) -> Result<Value, String> {
        let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
        let mut tab = Tab::new(runtime.handle(), Default::default());
        let record = Recording::default();
        tab.watch = Some(Arc::new(record.clone()));
        tab.settle = std::time::Duration::from_millis(self.settle);
        tab.load(&self.url)?;
        look(
            runtime.handle(),
            &tab,
            Some(&record),
            Choice { links: self.links },
        )
    }

    pub fn run(&self) -> ExitCode {
        let report = match self.report() {
            Ok(report) => report,
            Err(error) => {
                eprintln!("stint: {error}");
                return ExitCode::FAILURE;
            }
        };
        if self.json {
            println!("{report}");
        } else {
            print!("{}", plain(&report));
        }
        let kinds = ["errors", "warnings", "notices"];
        let counted = match self.fail_on.as_deref() {
            None => 0,
            Some("error") => 1,
            Some("warning") => 2,
            _ => 3,
        };
        let bad = kinds
            .iter()
            .take(counted)
            .any(|kind| report[*kind].as_u64() > Some(0));
        ExitCode::from(u8::from(bad))
    }
}

/// The report for somebody to read.
fn plain(report: &Value) -> String {
    let text = |value: &Value| value.as_str().unwrap_or("").to_owned();
    let some =
        |value: &Value, what: &str| format!("{value} {what}{}", if *value == 1 { "" } else { "s" });
    let mut lines = vec![
        format!("{} ({})", text(&report["url"]), report["status"]),
        format!(
            "{}, {}, {}. {}, {:.0} kB without images.",
            some(&report["errors"], "error"),
            some(&report["warnings"], "warning"),
            some(&report["notices"], "notice"),
            some(&report["traffic"]["requests"], "request"),
            report["traffic"]["bytes"].as_f64().unwrap_or(0.0) / 1e3
        ),
        String::new(),
    ];
    for finding in report["findings"].as_array().into_iter().flatten() {
        let count = finding["count"].as_u64().unwrap_or(1);
        lines.push(format!(
            "{:<8} {:<14} {}{}",
            text(&finding["severity"]),
            text(&finding["area"]),
            text(&finding["message"]),
            if count > 1 {
                format!(" ({count})")
            } else {
                String::new()
            }
        ));
        for about in finding["about"].as_array().into_iter().flatten() {
            lines.push(format!("{:24}{}", "", text(about)));
        }
    }
    lines.join("\n") + "\n"
}
