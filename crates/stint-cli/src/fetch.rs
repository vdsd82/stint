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
use stint_net::{Browser, ClientOptions, Identity, Platform};

use crate::browsing::{Network, proxy, set_timezone};

/// What to print for a page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Dump {
    /// The page's text, a line for each block.
    Text,
    /// The document as its scripts left it, as HTML.
    Html,
    /// The page's text as Markdown, with its links, lists and tables.
    Markdown,
    /// What the page says of itself, as JSON: its `meta` tags, Open Graph,
    /// Twitter cards, JSON-LD and microdata.
    Structured,
    /// Its links, as JSON.
    Links,
    /// Its tables, as JSON.
    Tables,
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

    /// Print only what this CSS selector matches: the first element with
    /// `--dump html`, and the text of each with `--dump text`.
    #[arg(long, alias = "dump-selector", value_name = "CSS")]
    pub selector: Option<String>,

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

    /// The most memory a page may hold while its scripts run. They are
    /// stopped if it needs more. Each worker may hold a quarter.
    #[arg(long, value_name = "MB", default_value_t = 1024,
          value_parser = clap::value_parser!(u32).range(128..=16384))]
    pub max_memory: u32,

    /// Keep running the page's timers for this long after it has loaded.
    #[arg(long, value_name = "MS", default_value_t = 0)]
    pub settle: u64,

    /// Wait until an element this CSS selector matches is in the page.
    /// Exits with 1 if none comes before the page has nothing left to do or
    /// `--timeout` is up.
    #[arg(long, value_name = "CSS", conflicts_with_all = ["no_scripts", "wait_script"])]
    pub wait_selector: Option<String>,

    /// Wait until this JavaScript expression is true, in the same way.
    #[arg(long, value_name = "JS", conflicts_with = "no_scripts")]
    pub wait_script: Option<String>,

    /// Run this JavaScript in each page before its own scripts. May be given
    /// more than once.
    #[arg(long, value_name = "JS")]
    pub inject_script: Vec<String>,

    /// Run the JavaScript in this file in each page before its own scripts,
    /// ahead of any `--inject-script`.
    #[arg(long, value_name = "FILE")]
    pub inject_script_file: Vec<std::path::PathBuf>,

    /// Start with the cookies in this file: the JSON that CDP, Puppeteer and
    /// Playwright write, or the `cookies.txt` of curl and wget.
    #[arg(long, value_name = "FILE")]
    pub cookie: Option<std::path::PathBuf>,

    /// Write the session's cookies to this file at the end, as JSON that
    /// `--cookie` reads. Only you can read the file.
    #[arg(long, value_name = "FILE")]
    pub cookie_jar: Option<std::path::PathBuf>,

    /// Don't load addresses like this one, where `*` stands for anything, as
    /// `*://*.example.com/*`. May be given more than once.
    #[arg(long, value_name = "PATTERN")]
    pub block_urls: Vec<String>,

    /// Exit with 22 when a page's HTTP status is 400 or more.
    #[arg(long)]
    pub fail_on_http_error: bool,

    /// Exit with 22 if any page requires browser verification.
    #[arg(long)]
    pub fail_on_challenge: bool,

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

    /// The time zone pages are in, by its IANA name, as `Asia/Kolkata`.
    /// This machine's otherwise.
    #[arg(long, value_name = "ZONE")]
    pub timezone: Option<String>,

    #[command(flatten)]
    pub network: Network,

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
        if let Some(selector) = &self.selector {
            if !matches!(self.dump, Dump::Text | Dump::Html) {
                return Err("--selector goes with --dump text or html".into());
            }
            stint_dom::SelectorList::parse(selector).map_err(|e| format!("--selector: {e}"))?;
        }
        if let Some(selector) = &self.wait_selector {
            stint_dom::SelectorList::parse(selector)
                .map_err(|e| format!("--wait-selector: {e}"))?;
        }
        let mut init_scripts = Vec::new();
        for path in &self.inject_script_file {
            let source = std::fs::read_to_string(path);
            init_scripts.push(source.map_err(|e| format!("{}: {e}", path.display()))?);
        }
        init_scripts.extend(self.inject_script.iter().cloned());
        let wait_for = self.wait_script.clone().or_else(|| {
            let selector = serde_json::json!(self.wait_selector.as_ref()?);
            Some(format!("document.querySelector({selector}) !== null"))
        });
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
        if let Some(zone) = &self.timezone {
            set_timezone(zone)?;
        }
        let mut network = ClientOptions {
            proxy: proxy(&self.proxy),
            cache: !self.no_cache,
            robots: self.obey_robots,
            blocked: self.block_urls.clone(),
            rate_limit: self.rate_limit.map(Duration::from_millis),
            ..ClientOptions::default()
        };
        self.network.apply(&mut network)?;
        Ok(Options {
            identity,
            network,
            budget: Budget {
                timeout: Duration::from_secs_f64(self.timeout),
                script_time: Duration::from_secs_f64(self.script_timeout),
                max_bytes: self.max_bytes,
                max_memory: (self.max_memory as usize) << 20,
                ..Budget::default()
            },
            scripts: !self.no_scripts,
            init_scripts,
            init_frames: false,
            wait_for,
            viewport: None,
            trace_api: self.trace_api || self.api_client.is_some(),
            storage: Some(Default::default()),
            timers: !self.no_timers,
            settle: Duration::from_millis(self.settle),
            workers: !self.no_workers,
            // The pages of one run share theirs, as they do their storage.
            service_workers: Some(Default::default()),
            frames: self.frames,
            timezone: None,
            stylesheets: match self.dump {
                Dump::Html | Dump::None => Stylesheets::Skip,
                _ if self.no_stylesheets => Stylesheets::Page,
                _ => Stylesheets::All,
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
    let mut refused = false;
    let batch = Batch::new(runtime.handle(), &options);
    if let Some(path) = &args.cookie {
        let loaded = std::fs::read_to_string(path)
            .map_err(|error| error.to_string())
            .and_then(|text| batch.cookies().map_or(Ok(0), |jar| jar.load(&text)));
        if let Err(error) = loaded {
            eprintln!("stint: {}: {error}", path.display());
            return ExitCode::from(2);
        }
    }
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
        let mut answer = None;
        let ask = args.asks().map(|(format, selector)| {
            let answer = &mut answer;
            move |page: &mut stint_core::loader::LivePage<'_>| {
                *answer = Some(crate::query::ask(page, format, selector));
            }
        });
        let outcome = batch.load_asking(&url, ask);
        let (mut page, wrong) = match page(&outcome, args, answer) {
            Ok(page) => (page, None),
            Err(error) => (String::new(), Some(error)),
        };
        failed |= outcome.state == LoadState::Failed || outcome.unmet.is_some() || wrong.is_some();
        refused |= (args.fail_on_http_error && outcome.status.is_some_and(|status| status >= 400))
            || (args.fail_on_challenge && outcome.challenge);
        if let Some(path) = &args.api_client
            && let Err(error) = crate::client::write(path, &outcome.api_calls)
        {
            eprintln!("stint: {}: {error}", path.display());
            failed = true;
        }
        let printed = if args.json {
            let mut line =
                serde_json::to_string(&Report::of(&outcome, args.dump, page, wrong.as_deref()))
                    .expect("a report serializes");
            line.push('\n');
            out.write_all(line.as_bytes())
        } else {
            if args.dump == Dump::Text
                && args.selector.is_none()
                && page.trim().is_empty()
                && !matches!(outcome.state, LoadState::Failed | LoadState::ScriptError)
            {
                eprintln!(
                    "stint: {url}: the page has no visible text; see what it sent with --dump html, or its errors with --console"
                );
            }
            if !page.is_empty() && !page.ends_with('\n') {
                page.push('\n');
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
            if let Some(why) = &outcome.unmet {
                eprintln!("stint: {url}: waited in vain: {why}");
            }
            if let Some(why) = wrong {
                eprintln!("stint: {url}: {why}");
            }
            if let Some(error) = &outcome.error {
                eprintln!("stint: {url}: {error}");
            }
            if outcome.state == LoadState::ScriptError {
                eprintln!(
                    "stint: read what the server sent with --no-scripts, or every error with --console"
                );
            }
        }
        if out.flush().is_err() {
            return ExitCode::FAILURE;
        }
    }
    if let Some(path) = &args.cookie_jar
        && let Some(jar) = batch.cookies()
        && let Err(error) = write_private(path, &jar.save())
    {
        eprintln!("stint: {}: {error}", path.display());
        failed = true;
    }
    if let Err(error) = args.network.finish(&options.network) {
        eprintln!("stint: {error}");
        failed = true;
    }
    if failed {
        ExitCode::FAILURE
    } else if refused {
        ExitCode::from(22)
    } else {
        ExitCode::SUCCESS
    }
}

impl Fetch {
    /// What to ask the page itself, as `query.js` knows it.
    fn asks(&self) -> Option<(&'static str, Option<&str>)> {
        match self.dump {
            Dump::Text => Some(("text", Some(self.selector.as_deref()?))),
            Dump::Html | Dump::None => None,
            Dump::Markdown => Some(("markdown", None)),
            Dump::Structured => Some(("structured", None)),
            Dump::Links => Some(("links", None)),
            Dump::Tables => Some(("tables", None)),
        }
    }
}

/// What `--dump` asks of the page, given what the page answered.
fn page(
    outcome: &LoadOutcome,
    args: &Fetch,
    answer: Option<Result<serde_json::Value, String>>,
) -> Result<String, String> {
    use serde_json::Value;
    let none = |selector: &str| format!("nothing in the page matches {selector:?}");
    Ok(match (args.dump, &args.selector) {
        // A load that failed says so itself.
        _ if outcome.state == LoadState::Failed => return Ok(String::new()),
        (Dump::None, _) => return Ok(String::new()),
        (Dump::Text, None) => return Ok(outcome.text()),
        (Dump::Html, None) => outcome.html(),
        (Dump::Html, Some(selector)) => {
            let list = stint_dom::SelectorList::parse(selector).map_err(|e| e.to_string())?;
            let document = &outcome.document;
            let found = document
                .subtree(document.document_node())
                .find(|key| document.is_element(*key) && list.matches_element(document, *key));
            stint_dom::to_html(document, Some(found.ok_or_else(|| none(selector))?))
        }
        (_, selector) => match (answer.ok_or("the page could not be asked")??, selector) {
            (Value::Array(texts), Some(selector)) => {
                if texts.is_empty() {
                    return Err(none(selector));
                }
                let texts: Vec<_> = texts.iter().filter_map(Value::as_str).collect();
                texts.join("\n")
            }
            (Value::String(text), _) => text,
            (value, _) => serde_json::to_string_pretty(&value).expect("JSON serializes"),
        },
    })
}

/// Write a file that only its owner may read, in place of any there is.
fn write_private(path: &std::path::Path, text: &str) -> io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path)?;
    // One that was there keeps the mode it had until now.
    #[cfg(unix)]
    file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    file.write_all(text.as_bytes())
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
    /// Errors and rejected promises of the page that nothing caught.
    script_errors: usize,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    markdown: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<serde_json::Value>,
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
    fn of(outcome: &'a LoadOutcome, dump: Dump, page: String, wrong: Option<&'a str>) -> Self {
        let (mut html, mut text, mut markdown, mut data) = (None, None, None, None);
        match dump {
            Dump::Html => html = Some(page),
            Dump::Text => text = Some(page),
            Dump::Markdown => markdown = Some(page),
            Dump::Structured | Dump::Links | Dump::Tables => {
                data = serde_json::from_str(&page).ok();
            }
            Dump::None => {}
        }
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
                LoadState::ScriptError => "script-error",
                LoadState::Failed => "failed",
            },
            error: outcome
                .error
                .as_deref()
                .or(outcome.unmet.as_deref())
                .or(wrong),
            scripts: outcome.scripts,
            script_errors: outcome.script_errors,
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
            markdown,
            data,
        }
    }
}

fn millis(time: Duration) -> u64 {
    time.as_millis().min(u128::from(u64::MAX)) as u64
}
