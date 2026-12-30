//! `stint fetch`: load pages, run their scripts, and print what they left
//! behind.
//!
//! The page runs on this thread, which becomes the isolate's; the network
//! runs on a runtime beside it.

use std::io::{self, BufRead, BufWriter, Write};
use std::process::ExitCode;
use std::time::Duration;

use clap::{Args, ValueEnum};
use serde::Serialize;
use stint_core::{Budget, LoadOutcome, LoadState, Options, Stylesheets, loader::Batch};
use stint_net::{Browser, ClientOptions, Identity, Platform, ProxySetting};

/// What to print for a page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Dump {
    /// The page's text, a line for each block.
    Text,
    /// The document as its scripts left it, as HTML.
    Html,
    /// Nothing: for `--console` and `--json`.
    None,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum BrowserArg {
    Chrome,
    Firefox,
    Safari,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum PlatformArg {
    Windows,
    Macos,
    Linux,
    Android,
    Ios,
}

#[derive(Args, Clone, Debug)]
pub struct Fetch {
    /// The addresses to load, one after the other.
    #[arg(required_unless_present = "stdin")]
    pub urls: Vec<String>,

    /// Read one URL per line and flush a JSON report after each load.
    #[arg(long, requires = "json", conflicts_with = "urls")]
    pub stdin: bool,

    /// What to print for each page.
    #[arg(long, value_enum, default_value_t = Dump::Text)]
    pub dump: Dump,

    /// Print one JSON object a page instead of the page itself.
    #[arg(long)]
    pub json: bool,

    /// Print what the page said through `console`, on stderr.
    #[arg(long)]
    pub console: bool,
    /// Include same-origin fetch/XHR paths and statuses in JSON. Paths may include IDs.
    #[arg(long, requires = "json")]
    pub trace_api: bool,
    /// Write a JavaScript client for successful GET paths from one page. Never overwrites a file.
    #[arg(long, value_name = "NEW.mjs")]
    pub api_client: Option<std::path::PathBuf>,

    /// Say this is the user agent, whatever else the identity is.
    #[arg(long, value_name = "UA")]
    pub user_agent: Option<String>,

    /// Present as this browser, down to its TLS fingerprint and HTTP/2.
    #[arg(long, value_enum)]
    pub browser: Option<BrowserArg>,

    /// Present as running on this platform. This machine's by default.
    #[arg(long, value_enum)]
    pub platform: Option<PlatformArg>,

    /// The languages asked for, as `Accept-Language` spells them.
    #[arg(long, value_name = "TAGS", default_value = "en-US,en;q=0.9")]
    pub language: String,

    /// Send a header with every request, as `Name: value`.
    #[arg(long = "header", value_name = "NAME: VALUE")]
    pub headers: Vec<String>,

    /// Connect through this proxy. `none` connects directly, `system`
    /// leaves it to the environment.
    #[arg(long, value_name = "URL", default_value = "system")]
    pub proxy: String,

    /// How long a whole load may take.
    #[arg(long, value_name = "SECS", default_value_t = 30.0)]
    pub timeout: f64,

    /// How long any one script may take before it is cut off.
    #[arg(long, value_name = "SECS", default_value_t = 10.0)]
    pub script_timeout: f64,

    /// The most bytes of a document to read.
    #[arg(long, default_value_t = 16 << 20)]
    pub max_bytes: usize,

    /// Keep running the page's timers for this long after it has loaded.
    #[arg(long, value_name = "MS", default_value_t = 0)]
    pub settle: u64,

    /// Don't run scripts.
    #[arg(long)]
    pub no_scripts: bool,

    /// Don't run timers.
    #[arg(long)]
    pub no_timers: bool,

    /// Don't let scripts make workers: a page then sees no `Worker` and no
    /// `navigator.serviceWorker`.
    #[arg(long)]
    pub no_workers: bool,

    /// Show what the `iframe` elements of the page show, as frames of their
    /// own up to 24, nested up to four deep. Off, an `iframe` is an empty
    /// element whose window shows nothing.
    #[arg(long)]
    pub frames: bool,

    /// Don't fetch external stylesheets. `--dump text` reads them to leave
    /// out text they hide; no other dump fetches them.
    #[arg(long)]
    pub no_stylesheets: bool,

    /// Ask the server every time, keeping no answer from earlier in the
    /// session however its headers say it may be kept.
    #[arg(long)]
    pub no_cache: bool,

    /// Obey each host's `robots.txt`: do not ask for what it refuses a
    /// crawler, and leave between requests the wait it asks for.
    #[arg(long)]
    pub obey_robots: bool,

    /// Leave at least this long between two requests to one host.
    #[arg(long, value_name = "MS")]
    pub rate_limit: Option<u64>,
}

impl Fetch {
    /// The settings of the loads, or what is wrong with the arguments.
    fn options(&self) -> Result<Options, String> {
        if self.api_client.is_some() && self.urls.len() != 1 {
            return Err("--api-client requires one URL".into());
        }
        for (flag, seconds) in [
            ("--timeout", self.timeout),
            ("--script-timeout", self.script_timeout),
        ] {
            if !seconds.is_finite() || seconds <= 0.0 {
                return Err(format!("{flag} must be more than zero seconds"));
            }
        }
        let platform = self.platform.map_or_else(Platform::host, Into::into);
        let mut identity = match self.browser {
            Some(browser) => Identity::emulated(browser.into(), platform),
            None => Identity {
                platform,
                ..Identity::honest()
            },
        };
        if let Some(user_agent) = &self.user_agent {
            identity = identity.with_user_agent(user_agent);
        }
        identity.accept_language = self.language.clone();
        identity.extra_headers.extend(headers(&self.headers)?);
        let proxy = match self.proxy.as_str() {
            "system" => ProxySetting::System,
            "none" => ProxySetting::None,
            url => ProxySetting::Url(url.to_owned()),
        };
        Ok(Options {
            identity,
            network: ClientOptions {
                proxy,
                cache: !self.no_cache,
                robots: self.obey_robots,
                rate_limit: self.rate_limit.map(Duration::from_millis),
                ..ClientOptions::default()
            },
            budget: Budget {
                timeout: Duration::from_secs_f64(self.timeout),
                script_time: Duration::from_secs_f64(self.script_timeout),
                max_bytes: self.max_bytes,
                ..Budget::default()
            },
            scripts: !self.no_scripts,
            init_scripts: Vec::new(),
            viewport: None,
            trace_api: self.trace_api || self.api_client.is_some(),
            storage: Some(Default::default()),
            timers: !self.no_timers,
            settle: Duration::from_millis(self.settle),
            workers: !self.no_workers,
            // The pages of one run share theirs, as they do their storage.
            service_workers: Some(Default::default()),
            frames: self.frames,
            stylesheets: match self.dump {
                Dump::Text if !self.no_stylesheets => Stylesheets::All,
                Dump::Text => Stylesheets::Page,
                Dump::Html | Dump::None => Stylesheets::Skip,
            },
        })
    }
}

/// Split `Name: value` arguments.
pub fn headers(given: &[String]) -> Result<Vec<(String, String)>, String> {
    given
        .iter()
        .map(|header| {
            let (name, value) = header
                .split_once(':')
                .ok_or_else(|| format!("--header wants \"Name: value\", not {header:?}"))?;
            Ok((name.trim().to_owned(), value.trim().to_owned()))
        })
        .collect()
}

impl From<BrowserArg> for Browser {
    fn from(browser: BrowserArg) -> Self {
        match browser {
            BrowserArg::Chrome => Self::Chrome,
            BrowserArg::Firefox => Self::Firefox,
            BrowserArg::Safari => Self::Safari,
        }
    }
}

impl From<PlatformArg> for Platform {
    fn from(platform: PlatformArg) -> Self {
        match platform {
            PlatformArg::Windows => Self::Windows,
            PlatformArg::Macos => Self::Macos,
            PlatformArg::Linux => Self::Linux,
            PlatformArg::Android => Self::Android,
            PlatformArg::Ios => Self::Ios,
        }
    }
}

/// Load every page, print what was asked for, and say how it went.
pub fn run(args: &Fetch) -> ExitCode {
    let options = match args.options() {
        Ok(options) => options,
        Err(error) => {
            eprintln!("stint: {error}");
            return ExitCode::from(2);
        }
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .expect("a runtime for the network");
    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());
    let mut failed = false;
    let batch = Batch::new(runtime.handle(), &options);
    let input = io::stdin();
    let stream = args
        .stdin
        .then(|| input.lock().lines())
        .into_iter()
        .flatten();
    for line in args.urls.iter().cloned().map(Ok).chain(stream) {
        let url = match line {
            Ok(url) => url,
            Err(err) => {
                eprintln!("stint: stdin: {err}");
                return ExitCode::FAILURE;
            }
        };
        let outcome = batch.load(&url);
        failed |= outcome.state == LoadState::Failed;
        if let Some(path) = &args.api_client
            && let Err(error) = crate::client::write(path, &outcome.api_calls)
        {
            eprintln!("stint: {}: {error}", path.display());
            failed = true;
        }
        let printed = if args.json {
            let mut line = serde_json::to_string(&Report::of(&outcome, args.dump))
                .expect("a report serializes");
            line.push('\n');
            out.write_all(line.as_bytes())
        } else {
            let page = page(&outcome, args.dump);
            if args.dump == Dump::Text
                && page.trim().is_empty()
                && outcome.state != LoadState::Failed
            {
                eprintln!(
                    "stint: {url}: the page has no visible text; see what it sent with --dump html, or its errors with --console"
                );
            }
            out.write_all(page.as_bytes())
        };
        if printed.is_err() {
            // Whoever was reading is gone; nothing more to say either.
            return ExitCode::SUCCESS;
        }
        if !args.json {
            if outcome.challenge {
                eprintln!(
                    "stint: browser verification required. Use an authorized browser session or official API."
                );
            }
            if !args.console
                && let Some(status @ 400..=599) = outcome.status
            {
                eprintln!("stint: {url}: HTTP {status}");
            }
            if args.console {
                for entry in &outcome.console {
                    eprintln!("[{}] {}", level(entry.level), entry.text);
                }
            }
            if let Some(error) = &outcome.error {
                eprintln!("stint: {url}: {error}");
            }
        }
        if out.flush().is_err() {
            return ExitCode::FAILURE;
        }
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// What `dump` asks of the page.
fn page(outcome: &LoadOutcome, dump: Dump) -> String {
    match dump {
        Dump::Text => outcome.text(),
        Dump::Html => {
            let mut html = outcome.html();
            if !html.ends_with('\n') {
                html.push('\n');
            }
            html
        }
        Dump::None => String::new(),
    }
}

fn level(level: stint_webapi::Level) -> String {
    format!("{level:?}").to_ascii_lowercase()
}

/// One page's load, as JSON.
#[derive(Serialize)]
struct Report<'a> {
    url: &'a str,
    status: Option<u16>,
    challenge: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    api_calls: Vec<serde_json::Value>,
    mime: Option<&'a str>,
    bytes: usize,
    state: &'a str,
    error: Option<&'a str>,
    scripts: usize,
    timers: usize,
    /// Timers still pending when the load ended. Each may change the page
    /// later, so a `loaded` page with pending timers may not be complete.
    pending_timers: usize,
    /// The addresses of the frames the page showed, when it showed any.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    frames: Vec<&'a str>,
    timings: Timings,
    console: Vec<Said<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    html: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<String>,
}

#[derive(Serialize)]
struct Timings {
    response_ms: Option<u64>,
    dom_content_loaded_ms: Option<u64>,
    load_ms: Option<u64>,
}

#[derive(Serialize)]
struct Said<'a> {
    level: String,
    text: &'a str,
}

impl<'a> Report<'a> {
    fn of(outcome: &'a LoadOutcome, dump: Dump) -> Self {
        let html = (dump == Dump::Html).then(|| outcome.html());
        let text = (dump == Dump::Text).then(|| outcome.text());
        Self {
            url: &outcome.url,
            status: outcome.status,challenge:outcome.challenge,
            api_calls:outcome.api_calls.iter().map(|r|serde_json::json!({"method":"GET","path":r.path,"status":r.status,"bytes":r.bytes,"initiator":if r.xhr{"xhr"}else{"fetch"}})).collect(),
            mime: outcome.mime.as_deref(),
            bytes: outcome.bytes,
            state: match outcome.state {
                LoadState::Loaded => "loaded",
                LoadState::Truncated => "truncated",
                LoadState::ScriptLimit => "script-limit",
                LoadState::Failed => "failed",
            },
            error: outcome.error.as_deref(),
            scripts: outcome.scripts,
            timers: outcome.timers,
            pending_timers: outcome.pending_timers,
            frames: outcome.frames.iter().map(String::as_str).collect(),
            timings: Timings {
                response_ms: outcome.timings.response.map(millis),
                dom_content_loaded_ms: outcome.timings.interactive.map(millis),
                load_ms: outcome.timings.load.map(millis),
            },
            console: outcome
                .console
                .iter()
                .map(|entry| Said {
                    level: level(entry.level),
                    text: &entry.text,
                })
                .collect(),
            html,
            text,
        }
    }
}

fn millis(time: Duration) -> u64 {
    time.as_millis().min(u128::from(u64::MAX)) as u64
}
