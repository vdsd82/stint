//! Local JSON endpoints. Each request owns a tab unless an explicit session
//! is provided. Batches do not share cookies or run user actions.
use crate::{
    actions,
    crawl::{self, Crawls, Sitemap},
    http::{Sessions, lock},
    mcp,
    picture::{Paper, Picture},
    query, render,
    tab::{SCHEME, Shared, Tab},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    sync::{
        Arc, Condvar, Mutex, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use stint_core::Options;
use tokio::runtime::Handle;

pub const FORMATS: &[&str] = &[
    "text",
    "html",
    "markdown",
    "links",
    "metadata",
    "tables",
    "snapshot",
    "images",
    "headings",
    "jsonld",
    "products",
    "article",
    "map",
    "console",
    "cookies",
    "png",
    "jpeg",
    "pdf",
    "chunks",
    "downloads",
    "har",
    "audit",
    "brand",
];
const MAX_OUTPUT: usize = 16 * 1024 * 1024;
const MAX_BATCH: usize = 20;
/// Pages of one batch read at once.
const BATCH_WORKERS: usize = 4;
const MAX_ACTIONS: usize = 50;
/// The longest a page may take to load, in milliseconds.
const MAX_TIMEOUT: u64 = 120_000;

/// Why a request was not carried out, in words and as a code that programs
/// can go by.
#[derive(Debug)]
pub struct Failure {
    pub status: u16,
    pub code: &'static str,
    pub message: String,
}
impl Failure {
    pub fn new(code: &'static str, message: impl ToString) -> Self {
        Self {
            status: 400,
            code,
            message: message.to_string(),
        }
    }
    pub fn invalid(message: impl ToString) -> Self {
        Self::new("invalid_request", message)
    }
    pub fn busy(message: &str) -> Self {
        Self {
            status: 503,
            ..Self::new("busy", message)
        }
    }
    pub fn json(&self) -> Value {
        json!({"error":self.message,"code":self.code})
    }
}
/// What went wrong with a page that had loaded.
impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self::new("page_failed", message)
    }
}

/// What a request is answered with.
pub enum Reply {
    Json(u16, Value),
    Bytes(&'static str, Vec<u8>),
}

/// How many pages may be at work at once. Others wait their turn.
pub struct Gate {
    room: Mutex<usize>,
    freed: Condvar,
}
pub struct Room<'a>(&'a Gate);
impl Drop for Room<'_> {
    fn drop(&mut self) {
        *lock(&self.0.room) += 1;
        self.0.freed.notify_one();
    }
}
impl Gate {
    fn new(room: usize) -> Self {
        Self {
            room: Mutex::new(room),
            freed: Condvar::new(),
        }
    }
    pub fn enter(&self, patience: Duration) -> Result<Room<'_>, Failure> {
        let waited = self
            .freed
            .wait_timeout_while(lock(&self.room), patience, |room| *room == 0);
        let (mut room, waited) = waited.unwrap_or_else(PoisonError::into_inner);
        if waited.timed_out() && *room == 0 {
            return Err(Failure::busy("Every page is busy. Try again in a moment"));
        }
        *room -= 1;
        Ok(Room(self))
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Field {
    selector: Option<String>,
    attribute: Option<String>,
    #[serde(default)]
    all: bool,
}

/// What to wait for before a page is read.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WaitFor {
    selector: Option<String>,
    script: Option<String>,
    timeout: Option<u64>,
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Request {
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
    /// How the page is asked for.
    headers: BTreeMap<String, String>,
    cookies: Vec<Value>,
    user_agent: Option<String>,
    timeout: Option<u64>,
    block: Vec<String>,
    scripts: bool,
    init_script: Option<String>,
    /// What is done with it once it has loaded.
    wait_for: Option<WaitFor>,
    script: Option<String>,
    best_attempt: bool,
    full_page: bool,
    /// How often to ask again for a page whose server fails or is busy.
    retries: u32,
    /// About how many tokens one of the `chunks` may have.
    max_tokens: Option<usize>,
    audit: crate::audit::Choice,
    /// How a picture is made, and how a PDF is laid out.
    picture: Picture,
    paper: Paper,
    /// What `/v1/map` lists.
    sitemap: Option<Sitemap>,
    search: Option<String>,
    /// How a crawl asks.
    #[serde(skip)]
    robots: Option<bool>,
    #[serde(skip)]
    delay: u64,
}

impl Default for Request {
    fn default() -> Self {
        Self {
            html: None,
            url: None,
            urls: Vec::new(),
            session: None,
            formats: Vec::new(),
            fields: BTreeMap::new(),
            rows: None,
            limit: None,
            viewport: None,
            settle: 0,
            actions: Vec::new(),
            previous: None,
            headers: BTreeMap::new(),
            cookies: Vec::new(),
            user_agent: None,
            timeout: None,
            block: Vec::new(),
            scripts: true,
            init_script: None,
            wait_for: None,
            script: None,
            best_attempt: false,
            full_page: false,
            retries: 0,
            max_tokens: None,
            audit: Default::default(),
            picture: Picture::default(),
            paper: Paper::default(),
            sitemap: None,
            search: None,
            robots: None,
            delay: 0,
        }
    }
}

pub fn validate_url(raw: &str) -> Result<(), String> {
    let url = url::Url::parse(raw).map_err(|_| "Invalid URL")?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("Expected an HTTP(S) URL without embedded credentials".into());
    }
    Ok(())
}

/// Whether a text may be sent as a header, or as its name.
pub fn sendable(name: &str, value: &str) -> bool {
    let token = |c: u8| c.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&c);
    let own = [
        "host",
        "content-length",
        "transfer-encoding",
        "connection",
        "cookie",
    ];
    !name.is_empty()
        && name.bytes().all(token)
        && !own.iter().any(|own| name.eq_ignore_ascii_case(own))
        && value
            .bytes()
            .all(|c| c == b'\t' || (c >= 0x20 && c != 0x7f))
}

/// The words of a search that an address has to have, all of them.
fn matching(urls: &mut Vec<String>, search: &str) {
    let search = search.to_lowercase();
    urls.retain(|url| {
        let url = url.to_lowercase();
        search.split_whitespace().all(|word| url.contains(word))
    });
}

impl Request {
    /// Whether it says which page it is about.
    pub fn names_a_page(&self) -> bool {
        self.url.is_some()
            || self.html.is_some()
            || self.session.is_some()
            || self.previous.is_some()
            || !self.urls.is_empty()
    }

    /// Ask as a crawler does.
    pub fn politely(&mut self, robots: bool, delay: u64) {
        self.robots = Some(robots);
        self.delay = delay;
    }

    pub fn validate(&mut self, route: &str) -> Result<(), String> {
        if route == "parse" {
            if self.html.is_none()
                || self.url.is_some()
                || !self.urls.is_empty()
                || self.session.is_some()
                || !self.actions.is_empty()
                || self.viewport.is_some()
                || self.settle != 0
                || self.changes_loading()
                || self.wait_for.is_some()
                || self.script.is_some()
                || self.formats.iter().any(|f| {
                    matches!(
                        f.as_str(),
                        "png"
                            | "jpeg"
                            | "pdf"
                            | "snapshot"
                            | "map"
                            | "console"
                            | "cookies"
                            | "downloads"
                            | "har"
                            | "audit"
                            | "brand"
                    )
                })
            {
                return Err("parse requires html and supports static extraction only".into());
            }
        } else if self.html.is_some() {
            if !matches!(route, "screenshot" | "pdf") {
                return Err("Use /v1/parse for supplied HTML".into());
            }
            if self.url.is_some() || self.session.is_some() {
                return Err("Provide html or a url, not both".into());
            }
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
        } else if route != "crawl"
            && (!self.urls.is_empty()
                || (self.url.is_none() && self.session.is_none() && self.html.is_none()))
        {
            return Err("Provide a url or an open session".into());
        }
        if self.settle > 5000
            || self.actions.len() > MAX_ACTIONS
            || self.fields.len() > 64
            || !(1..=1000).contains(&self.limit.unwrap_or(100))
        {
            return Err("Limits: settle 5000 ms, 50 actions, 64 fields, limit 1..1000".into());
        }
        if !(1..=MAX_TIMEOUT).contains(&self.timeout.unwrap_or(1))
            || self.headers.len() > 64
            || self.cookies.len() > 300
            || self.block.len() > 256
        {
            return Err(
                "Limits: timeout 1..120000 ms, 64 headers, 300 cookies, 256 blocked patterns"
                    .into(),
            );
        }
        if self.retries > 5 || !(50..=100_000).contains(&self.max_tokens.unwrap_or(500)) {
            return Err("Limits: 5 retries, maxTokens 50..100000".into());
        }
        if let Some((name, _)) = self.headers.iter().find(|(k, v)| !sendable(k, v)) {
            return Err(format!(
                "{name:?} is not a header to send. Use cookies for those"
            ));
        }
        if self
            .user_agent
            .as_ref()
            .is_some_and(|agent| !sendable("user-agent", agent))
        {
            return Err("userAgent cannot be sent".into());
        }
        if self
            .viewport
            .is_some_and(|v| v.iter().any(|n| !(1..=4096).contains(n)))
        {
            return Err("Viewport dimensions must be 1..4096".into());
        }
        let loads = self.url.is_some()
            || !self.urls.is_empty()
            || route == "crawl"
            || self.html.is_some() && route != "parse";
        if self.viewport.is_some() && !loads {
            return Err("Set viewport when loading a URL".into());
        }
        if !loads && self.changes_loading() {
            return Err(
                "Set headers, userAgent, timeout, block, scripts and initScript when loading a URL"
                    .into(),
            );
        }
        if let Some(wait) = &self.wait_for
            && (wait.selector.is_none() && wait.script.is_none()
                || wait.timeout.is_some_and(|time| time > actions::LONGEST))
        {
            return Err(
                "waitFor takes a selector or a script, and a timeout up to 60000 ms".into(),
            );
        }
        if route == "evaluate" && self.script.is_none() {
            return Err("Supply a script".into());
        }
        if route != "map" && (self.sitemap.is_some() || self.search.is_some()) {
            return Err("sitemap and search are for /v1/map".into());
        }
        if self.rows.is_some() && self.fields.is_empty()
            || route == "extract" && self.fields.is_empty()
        {
            return Err("Supply a nonempty fields object".into());
        }
        if self.previous.as_ref().is_some_and(|v| !v.is_object()) {
            return Err("previous must be a prior data object".into());
        }
        let kind = if self.formats.iter().any(|f| f == "jpeg") {
            "jpeg"
        } else {
            "png"
        };
        self.picture.check(kind)?;
        self.paper.told()?;
        for action in &self.actions {
            actions::validate(action)?;
        }
        let forced = match route {
            "content" => Some("html"),
            "screenshot" => Some("png"),
            "pdf" => Some("pdf"),
            "map" => Some("map"),
            "download" => Some("downloads"),
            "audit" => Some("audit"),
            "brand" => Some("brand"),
            "markdown" => Some("markdown"),
            "links" => Some("links"),
            _ => None,
        };
        if let Some(format) = forced {
            let other = route == "screenshot" && self.formats == ["jpeg"];
            if !self.formats.is_empty() && !other {
                return Err("Use /v1/scrape to choose formats".into());
            }
            if !other {
                self.formats.push(format.into());
            }
        }
        if self.formats.is_empty() && self.fields.is_empty() && self.script.is_none() {
            self.formats.push("markdown".into())
        }
        for f in &self.formats {
            if !FORMATS.contains(&f.as_str()) {
                return Err(format!("Unknown format: {f}"));
            }
        }
        if !loads && self.formats.iter().any(|f| f == "har") {
            return Err("har records a load: give a url".into());
        }
        self.formats.sort();
        self.formats.dedup();
        Ok(())
    }

    /// Whether it says how a page is asked for, beside its cookies.
    fn changes_loading(&self) -> bool {
        !self.headers.is_empty()
            || self.user_agent.is_some()
            || self.timeout.is_some()
            || !self.block.is_empty()
            || !self.scripts
            || self.init_script.is_some()
    }

    /// The settings to load its pages with.
    pub fn options(&self, mut options: Options) -> Options {
        options.identity.extra_headers = self.headers.clone().into_iter().collect();
        if let Some(agent) = &self.user_agent {
            options.identity.user_agent = Some(agent.clone());
        }
        if let Some(timeout) = self.timeout {
            options.budget.timeout = Duration::from_millis(timeout);
        }
        options.network.blocked = self.block.clone();
        options.scripts = self.scripts;
        if let Some(robots) = self.robots {
            options.network.robots |= robots;
        }
        if self.delay > 0 {
            options.network.rate_limit = Some(Duration::from_millis(self.delay));
        }
        options
    }

    /// Give a session the cookies there are for it. Those that name neither
    /// a domain nor an address are for `url`.
    pub fn prepare(&self, session: &Shared, url: &str) -> Result<(), Failure> {
        if self.cookies.is_empty() {
            return Ok(());
        }
        let mut list = self.cookies.clone();
        for cookie in &mut list {
            if !cookie.is_object() {
                return Err(Failure::invalid("Expected cookies as objects"));
            }
            if cookie["domain"].is_null() && cookie["url"].is_null() {
                cookie["url"] = json!(url);
            }
        }
        let list = Value::Array(list).to_string();
        let jar = session.cookies()?;
        stint_net::Jar::default()
            .load(&list)
            .map_err(Failure::invalid)?;
        jar.load(&list).map_err(Failure::invalid)?;
        Ok(())
    }

    /// Do what the client wants done before the page is read.
    fn act(&self, tab: &mut Tab) -> Result<(), Failure> {
        if let Some(wait) = &self.wait_for {
            let timeout = wait.timeout.unwrap_or(10_000);
            let late = |why: String| Failure::new("wait_timeout", why);
            if let Some(selector) = &wait.selector {
                let there = format!("document.querySelector({}) !== null", json!(selector));
                actions::wait_until(tab, &there, timeout).map_err(late)?;
            }
            if let Some(script) = &wait.script {
                actions::wait_until(tab, script, timeout).map_err(late)?;
            }
        }
        for (at, action) in self.actions.iter().enumerate() {
            mcp::call(tab, action).map_err(|why| {
                let name = action["name"].as_str().unwrap_or("");
                Failure::new(
                    "action_failed",
                    format!("Action {} ({name}): {why}", at + 1),
                )
            })?;
        }
        Ok(())
    }

    /// Open its page, or the one it is given.
    fn open(&self, tab: &mut Tab, url: Option<&str>, parse: bool) -> Result<(), Failure> {
        let failed = |why: String| Failure::new("load_failed", why);
        if let Some([w, h]) = self.viewport {
            tab.size = (w, h)
        }
        if self.picture.dark && (url.is_some() || self.html.is_some()) {
            tab.media.insert(SCHEME.into(), "dark".into());
        }
        if let Some(html) = &self.html {
            if !parse {
                tab.options = self.options(tab.usual());
            }
            tab.load("about:blank").map_err(failed)?;
            let html = json!(html);
            let put = if parse {
                format!(
                    "globalThis.__parsed = new DOMParser().parseFromString({html}, 'text/html'); true"
                )
            } else {
                format!("document.open(); document.write({html}); document.close(); true")
            };
            query::evaluate(tab, put)?;
            if self.settle > 0 {
                actions::linger(tab, Duration::from_millis(self.settle))?;
            }
        } else if let Some(url) = url {
            validate_url(url).map_err(Failure::invalid)?;
            tab.options = self.options(tab.usual());
            self.prepare(tab.session(), url)?;
            tab.settle = Duration::from_millis(self.settle);
            if let Some(script) = &self.init_script {
                tab.scripts.insert(0, script.clone());
            }
            let loaded = self.load(tab, url).map_err(failed);
            tab.scripts.remove(&0);
            loaded?;
        } else if tab.url.is_empty() {
            return Err(Failure::invalid("Load a URL in this session first"));
        } else {
            self.prepare(tab.session(), &tab.url)?;
            if self.settle > 0 {
                actions::linger(tab, Duration::from_millis(self.settle))?;
            }
        }
        Ok(())
    }

    /// Load a page, again and with ever more patience if that may help.
    fn load(&self, tab: &mut Tab, url: &str) -> Result<(), String> {
        let mut left = self.retries;
        let mut wait = Duration::from_millis(500);
        loop {
            let loaded = tab.load(url);
            let (again, asked) = match &loaded {
                Ok(()) if matches!(tab.status, 429 | 500 | 502 | 503 | 504) => {
                    let after = tab.run(|page| {
                        let mut headers = page.response_headers().iter();
                        let after = headers.find(|(name, _)| name == "retry-after")?;
                        after.1.trim().parse().ok().map(Duration::from_secs)
                    })?;
                    (true, after)
                }
                Ok(()) => (false, None),
                // A file, or an address nobody may ask for, stays so.
                Err(why) => (
                    ["connection", "timed out", "body error"]
                        .iter()
                        .any(|kind| why.contains(kind)),
                    None,
                ),
            };
            if left == 0 || !again {
                return loaded;
            }
            left -= 1;
            std::thread::sleep(asked.unwrap_or(wait).min(Duration::from_secs(30)));
            wait *= 2;
        }
    }

    /// Open a page and read it.
    pub fn page(&self, tab: &mut Tab, url: Option<&str>) -> Result<Value, Failure> {
        let has = |format: &str| self.formats.iter().any(|f| f == format);
        let record = (url.is_some() && (has("har") || has("audit"))).then(|| {
            let record = stint_net::Recording::default();
            tab.watch = Some(Arc::new(record.clone()));
            record
        });
        let read = self.read(tab, url, record.as_ref());
        if record.is_some() {
            tab.watch = None;
        }
        read
    }

    fn read(
        &self,
        tab: &mut Tab,
        url: Option<&str>,
        record: Option<&stint_net::Recording>,
    ) -> Result<Value, Failure> {
        let parse = self.html.is_some()
            && !self
                .formats
                .iter()
                .any(|f| matches!(f.as_str(), "png" | "jpeg" | "pdf"));
        self.open(tab, url, parse)?;
        let mut warning = None;
        match self.act(tab) {
            // What there is, is what the client asked for in that case.
            Err(failure) if self.best_attempt => warning = Some(failure),
            other => other?,
        }
        let script = match &self.script {
            Some(script) => {
                let value = query::evaluate(tab, script.clone())
                    .map_err(|why| Failure::new("script_failed", why))?;
                tab.follow(false)?;
                Some(value)
            }
            None => None,
        };
        if self.formats.iter().any(|f| f == "downloads") {
            crate::saving::wait_for_file(tab, Duration::from_secs(5))?;
        }
        let files = std::mem::take(&mut tab.files);
        let opened: Vec<String> = std::mem::take(&mut tab.opened)
            .into_iter()
            .map(|(_, url)| url)
            .filter(|url| url != "about:blank")
            .collect();
        let evaluate = |source: String| {
            if parse {
                query::evaluate(
                    tab,
                    format!("((document)=>({source}))(globalThis.__parsed)"),
                )
            } else {
                query::evaluate(tab, source)
            }
        };
        let html = self.html.as_deref().filter(|_| parse);
        let custom = self.formats.iter().any(|f| {
            matches!(
                f.as_str(),
                "images" | "headings" | "jsonld" | "products" | "article" | "map"
            )
        });
        let mut data = if custom || !self.fields.is_empty() {
            let options = json!({"fields":self.fields.iter().collect::<Vec<_>>(),"rows":self.rows,
                "limit":self.limit.unwrap_or(100),"formats":self.formats});
            let script = include_str!("extract.js");
            query::extract(tab, html, script, options.to_string())?
        } else {
            json!({})
        };
        if !data.is_object() {
            return Err("Invalid extraction result".to_owned().into());
        }
        for format in &self.formats {
            let key = format.as_str();
            data[key] = match key {
                "text" if parse => {
                    let html = html.unwrap_or_default();
                    let document = stint_dom::parse_html(html.as_bytes()).document;
                    let styles = stint_dom::Styles::in_document(&document, tab.size);
                    Value::String(stint_dom::to_visible_text(&document, &styles))
                }
                "html" if parse => evaluate("document.documentElement.outerHTML".into())?,
                "links" | "tables" | "metadata" | "markdown" if parse => query::extract(
                    tab,
                    html,
                    include_str!("query.js"),
                    format!("{}, null", json!(key)),
                )?,
                "png" | "jpeg" | "pdf" => Value::String(render::encoded(
                    tab,
                    &render::Shot {
                        format: key.to_owned(),
                        full: self.full_page,
                        fit: self.settle > 0,
                        picture: self.picture.clone(),
                        paper: self.paper.clone(),
                    },
                )?),
                "chunks" => {
                    let markdown = if parse {
                        let arguments = "\"markdown\", null".into();
                        query::extract(tab, html, include_str!("query.js"), arguments)?
                    } else {
                        Value::String(query::read(tab, "markdown", None)?)
                    };
                    let markdown = markdown.as_str().unwrap_or_default();
                    crate::chunks::told(markdown, self.max_tokens.unwrap_or(500))
                }
                "downloads" => files
                    .iter()
                    .map(|file| {
                        use base64::Engine;
                        let mut about = file.about();
                        let data = base64::engine::general_purpose::STANDARD.encode(&*file.bytes);
                        about["base64"] = json!(data);
                        about
                    })
                    .collect(),
                "har" => record.map(stint_net::Recording::har).unwrap_or_default(),
                "audit" => crate::audit::look(tab.io(), tab, record, self.audit)?,
                "brand" => crate::brand::look(tab)?,
                "console" => actions::console(tab)?,
                "cookies" => actions::cookies(tab)?,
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
        if let Some(value) = script {
            data["result"] = value;
        }
        // What the page gave beside itself, for the client to go after.
        if !files.is_empty() && !self.formats.iter().any(|f| f == "downloads") {
            result["downloaded"] = files.iter().map(crate::tab::File::about).collect();
            tab.files = files;
        }
        if !opened.is_empty() {
            result["opened"] = json!(opened);
        }
        if let Some(failure) = warning {
            result["warning"] = failure.json();
        }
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

/// Serves the endpoints under `/v1/`.
pub struct Service {
    io: Handle,
    gate: Arc<Gate>,
    sessions: Sessions<Tab>,
    crawls: Crawls,
}

/// How long a request waits for room to open a page.
const PATIENCE: Duration = Duration::from_secs(30);

fn unknown() -> Failure {
    Failure {
        status: 404,
        ..Failure::new("not_found", "Unknown endpoint or session")
    }
}
fn wrong() -> Failure {
    Failure {
        status: 405,
        ..Failure::new("wrong_method", "Method not allowed")
    }
}

impl Service {
    pub fn new(io: &Handle) -> Self {
        let cores = std::thread::available_parallelism().map_or(4, usize::from);
        Self {
            io: io.clone(),
            gate: Arc::new(Gate::new((2 * cores).clamp(4, 16))),
            sessions: Sessions::new(16),
            crawls: Crawls::default(),
        }
    }

    /// What `/metrics` tells of now.
    pub fn gauges(&self) -> [(&'static str, usize); 3] {
        [
            ("stint_sessions", self.sessions.list().len()),
            ("stint_crawls", self.crawls.count()),
            ("stint_pages_free", *lock(&self.gate.room)),
        ]
    }

    /// Save a file, the one at an address or the last that a page gave.
    fn download(&self, data: Value) -> Result<(u16, crate::tab::File), Failure> {
        let mut req: Request = serde_json::from_value(data).map_err(Failure::invalid)?;
        req.validate("download").map_err(Failure::invalid)?;
        let shared;
        let mut own;
        let mut held;
        let tab = if let Some(id) = &req.session {
            let tab = self.sessions.get(id);
            shared = tab.ok_or_else(|| Failure::new("unknown_session", "Unknown session"))?;
            held = lock(&shared);
            &mut *held
        } else {
            own = Tab::new(&self.io, Default::default());
            &mut own
        };
        let _room = self.gate.enter(PATIENCE)?;
        if let Some(url) = &req.url
            && req.actions.is_empty()
            && req.script.is_none()
            && req.wait_for.is_none()
        {
            let failed = |why: String| Failure::new("load_failed", why);
            let options = req.options(tab.usual());
            req.prepare(tab.session(), url)?;
            let arrived = tab.session().ask(&self.io, &options, url).map_err(failed)?;
            let status = arrived.status();
            if status >= 400 {
                return Err(failed(format!("The server answered with status {status}")));
            }
            let file = crate::tab::File::read(&self.io, arrived, "").map_err(failed)?;
            return Ok((status, file));
        }
        // They are taken as they are, and not through JSON.
        req.formats = vec!["cookies".into()];
        req.page(tab, req.url.as_deref())?;
        crate::saving::wait_for_file(tab, Duration::from_secs(5))?;
        let file = tab.files.pop();
        let file = file.ok_or_else(|| Failure::new("action_failed", "The page gave no file"))?;
        Ok((tab.status, file))
    }

    pub fn dispatch(&self, method: &str, route: &str, data: Value, accept: &str) -> Reply {
        if (method, route) == ("POST", "download") {
            return match self.download(data) {
                Ok((_, file)) if accept.contains("application/octet-stream") => Reply::Bytes(
                    "application/octet-stream",
                    Arc::try_unwrap(file.bytes).unwrap_or_else(|bytes| (*bytes).clone()),
                ),
                Ok((status, file)) if file.bytes.len() < MAX_OUTPUT / 4 * 3 => {
                    use base64::Engine;
                    let mut about = file.about();
                    let data = base64::engine::general_purpose::STANDARD.encode(&*file.bytes);
                    about["base64"] = json!(data);
                    Reply::Json(200, json!({"status":status,"url":file.url,"data":about}))
                }
                Ok(_) => {
                    let why = "Send Accept: application/octet-stream for a file over 12 MiB";
                    Reply::Json(400, Failure::new("too_large", why).json())
                }
                Err(failure) => Reply::Json(failure.status, failure.json()),
            };
        }
        match self.answer(method, route, data) {
            Ok(value) => raw(route, accept, value),
            Err(failure) => Reply::Json(failure.status, failure.json()),
        }
    }

    fn answer(&self, method: &str, route: &str, data: Value) -> Result<Value, Failure> {
        let (route, asked) = route.split_once('?').unwrap_or((route, ""));
        let parts: Vec<&str> = route.split('/').collect();
        Ok(match (method, parts.as_slice()) {
            ("GET", ["health"]) => {
                json!({"version":stint_core::VERSION,"formats":FORMATS,"maxBatch":MAX_BATCH})
            }
            ("GET", ["openapi.json"]) => crate::openapi::document(),
            ("POST", ["sessions"]) => {
                let id = self
                    .sessions
                    .open(|| Tab::new(&self.io, Default::default()))
                    .ok_or_else(|| Failure {
                        status: 429,
                        ..Failure::new("too_many", "Close an unused session first")
                    })?;
                json!({"session":id})
            }
            ("GET", ["sessions"]) => {
                let list = self.sessions.list().into_iter();
                let list: Vec<Value> = list.map(|(id, tab)| about(&id, &tab)).collect();
                json!({"sessions":list})
            }
            ("GET", ["sessions", id]) => {
                let tab = self.sessions.get(id).ok_or_else(unknown)?;
                about(id, &tab)
            }
            ("DELETE", ["sessions", id]) => {
                if !self.sessions.close(id) {
                    return Err(unknown());
                }
                Value::Null
            }
            ("GET", ["sessions", id, "cookies"]) => {
                let tab = self.sessions.get(id).ok_or_else(unknown)?;
                let cookies = actions::cookies(&lock(&tab))?;
                json!({"cookies":cookies})
            }
            ("PUT", ["sessions", id, "cookies"]) => {
                let tab = self.sessions.get(id).ok_or_else(unknown)?;
                let set = actions::set_cookies(&lock(&tab), &data["cookies"]);
                json!({"set":set.map_err(Failure::invalid)?})
            }
            ("DELETE", ["sessions", id, "cookies"]) => {
                let tab = self.sessions.get(id).ok_or_else(unknown)?;
                lock(&tab).cookies()?.remove(None, None, None);
                Value::Null
            }
            ("POST", ["crawl"]) => self.crawls.start(&self.io, &self.gate, data)?,
            ("GET", ["crawl"]) => self.crawls.list(),
            ("GET", ["crawl", id]) => {
                let (mut offset, mut limit) = (0, 20);
                for (key, value) in url::form_urlencoded::parse(asked.as_bytes()) {
                    let number = value.parse::<usize>();
                    let number = number.map_err(|_| Failure::invalid(format!("{key} is a number")));
                    match &*key {
                        "offset" => offset = number?,
                        "limit" => limit = number?.clamp(1, 100),
                        _ => return Err(Failure::invalid("Use offset and limit")),
                    }
                }
                self.crawls.show(id, offset, limit).ok_or_else(unknown)?
            }
            ("DELETE", ["crawl", id]) => self.crawls.cancel(id).ok_or_else(unknown)?,
            ("POST", _) if PAGES.contains(&route) => self.execute(route, data)?,
            (_, ["health" | "openapi.json" | "sessions" | "crawl", ..]) => return Err(wrong()),
            _ if PAGES.contains(&route) => return Err(wrong()),
            _ => return Err(unknown()),
        })
    }

    fn execute(&self, route: &str, data: Value) -> Result<Value, Failure> {
        let mut req: Request = serde_json::from_value(data).map_err(Failure::invalid)?;
        req.validate(route).map_err(Failure::invalid)?;
        let large = |what: &str| Failure::new("too_large", format!("{what} exceeds 16 MiB"));
        if route == "batch/scrape" {
            let items = self.batch(&req);
            if items
                .iter()
                .map(|item| item.to_string().len())
                .sum::<usize>()
                > MAX_OUTPUT
            {
                return Err(large("Batch response"));
            }
            return Ok(json!({"results":items}));
        }
        let result = if route == "map" && req.sitemap.is_some_and(|s| s != Sitemap::Skip) {
            self.map(&req)?
        } else {
            let mut result = if let Some(id) = &req.session {
                let tab = self.sessions.get(id);
                let tab = tab.ok_or_else(|| Failure::new("unknown_session", "Unknown session"))?;
                // Its turn first, then room: a request that waits for its
                // session holds nobody else up.
                let mut tab = lock(&tab);
                let _room = self.gate.enter(PATIENCE)?;
                req.page(&mut tab, req.url.as_deref())?
            } else {
                let _room = self.gate.enter(PATIENCE)?;
                let mut tab = Tab::new(&self.io, Default::default());
                req.page(&mut tab, req.url.as_deref())?
            };
            if let Some(search) = &req.search {
                let found = &mut result["data"]["map"];
                let mut urls = serde_json::from_value(found.take()).unwrap_or_default();
                matching(&mut urls, search);
                *found = json!(urls);
            }
            result
        };
        if result.to_string().len() > MAX_OUTPUT {
            return Err(large("Response"));
        }
        Ok(result)
    }

    /// Read some pages, a few at a time, and answer in their order.
    fn batch(&self, req: &Request) -> Vec<Value> {
        let next = AtomicUsize::new(0);
        let items = Mutex::new(vec![Value::Null; req.urls.len()]);
        std::thread::scope(|scope| {
            for _ in 0..BATCH_WORKERS.min(req.urls.len()) {
                scope.spawn(|| {
                    while let Some(at) = Some(next.fetch_add(1, Ordering::Relaxed))
                        && let Some(url) = req.urls.get(at)
                    {
                        let read = self.gate.enter(PATIENCE).and_then(|_room| {
                            req.page(&mut Tab::new(&self.io, Default::default()), Some(url))
                        });
                        lock(&items)[at] = read.unwrap_or_else(|failure| failure.json());
                    }
                });
            }
        });
        items.into_inner().unwrap_or_else(PoisonError::into_inner)
    }

    /// The addresses of a site: those its sitemaps list, then those its page
    /// links to.
    fn map(&self, req: &Request) -> Result<Value, Failure> {
        let url = req.url.as_deref();
        let url = url.ok_or_else(|| Failure::invalid("sitemap needs a url"))?;
        let start = url::Url::parse(url).map_err(Failure::invalid)?;
        let _room = self.gate.enter(PATIENCE)?;
        let session = Shared::default();
        let mut tab = Tab::new(&self.io, session.new_tab());
        let options = req.options(tab.usual());
        req.prepare(&session, url)?;
        let listed = crawl::sitemaps(&self.io, &session, &options, &start, Duration::MAX);
        let here = listed
            .into_iter()
            .filter(|url| url.origin() == start.origin());
        let mut urls: Vec<String> = here.map(String::from).collect();
        let mut result = json!({"url":url,"listed":urls.len()});
        if req.sitemap == Some(Sitemap::Include) {
            let page = req.page(&mut tab, Some(url))?;
            let linked = page["data"]["map"].as_array().into_iter().flatten();
            urls.extend(linked.filter_map(|url| url.as_str().map(str::to_owned)));
            result["status"] = page["status"].clone();
            result["url"] = page["url"].clone();
        }
        let mut seen = HashSet::new();
        urls.retain(|url| seen.insert(url.clone()));
        if let Some(search) = &req.search {
            matching(&mut urls, search);
        }
        urls.truncate(req.limit.unwrap_or(100));
        result["data"] = json!({"map":urls});
        Ok(result)
    }
}

/// The endpoints that read a page.
pub const PAGES: &[&str] = &[
    "scrape",
    "batch/scrape",
    "parse",
    "extract",
    "evaluate",
    "content",
    "markdown",
    "links",
    "map",
    "screenshot",
    "pdf",
    "download",
    "audit",
    "brand",
];

/// What a client is told of a session. One at work says no more than that.
fn about(id: &str, tab: &Mutex<Tab>) -> Value {
    match tab.try_lock() {
        Ok(tab) => json!({"session":id,"busy":false,"url":tab.url,"status":tab.status}),
        Err(_) => json!({"session":id,"busy":true}),
    }
}

/// The picture itself, for a client that asks for one rather than JSON.
fn raw(route: &str, accept: &str, value: Value) -> Reply {
    let wants = |mime: &str| accept.split(',').any(|part| part.trim().starts_with(mime));
    let status = if value.is_null() { 204 } else { 200 };
    if matches!(route, "screenshot" | "pdf") {
        use base64::Engine;
        for (format, mime) in [
            ("png", "image/png"),
            ("jpeg", "image/jpeg"),
            ("pdf", "application/pdf"),
        ] {
            let wanted = wants(mime) || format != "pdf" && wants("image/*");
            if wanted
                && let Some(data) = value["data"][format].as_str()
                && let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data)
            {
                return Reply::Bytes(mime, bytes);
            }
        }
    }
    Reply::Json(status, value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use stint_testing::{FixtureServer, Route};

    const PAGE: &str = r##"<html><head><title>Shop</title><style>
        .gone { display: none } .veiled { visibility: hidden } .back { visibility: visible }
        @media (max-width: 600px) { .wide { display: none } }
        </style><noscript><i>no scripts</i></noscript></head><body><noscript><p>turned off</p></noscript>
        <h2 class="gone">secret heading</h2><h2>Tea</h2>
        <article class="gone"><h1>secret article</h1></article>
        <article><nav><h1>menu</h1></nav><h1 class="gone">secret title</h1><h1>Green tea</h1>
          <p class="gone">secret paragraph</p><p class="veiled">secret veil <b class="back">fresh</b></p>
          <p class="wide">wide only</p> <p hidden style="display: block">shown again</p>
          <ul><li class="veiled">secret item</li><li>leaf</li></ul>
          <pre>a  <i class="gone">secret code</i>b</pre></article>
        <div class="offer"><s class="gone" data-id="7">secret price</s><s>9</s><script>let secret</script></div>
        <table><tr class="gone"><td>secret row</td></tr><tr><td>x</td><td class="gone">secret cell</td></tr></table>
        <a href="/secret-free"><span class="gone">secret link</span>more</a>
        </body></html>"##;

    fn ask() -> Value {
        json!({"formats":["text","markdown","article","headings","tables","links"],"limit":2,
            "rows":".offer","fields":{
                "price":{"selector":"s"},"prices":{"selector":"s","all":true},
                "id":{"selector":"s","attribute":"data-id"},"code":{"selector":"script"},
                "none":{"selector":".gone"},"whole":{}}})
    }

    fn check(data: &Value) {
        assert_eq!(
            data["fields"],
            json!([{"price":"9","prices":["9"],"id":"7","code":"let secret","none":null,"whole":"9"}])
        );
        assert_eq!(
            data["headings"],
            json!([{"level":2,"text":"Tea"},{"level":1,"text":"menu"}])
        );
        assert_eq!(data["tables"], json!([[["x"]]]));
        assert_eq!(data["links"][0]["text"], "more");
        assert_eq!(data["article"]["title"], "Green tea");
        assert_eq!(
            data["article"]["text"],
            "Green tea fresh wide only shown again leaf a b"
        );
        let markdown = data["markdown"].as_str().unwrap();
        for kept in [
            "## Tea",
            "# Green tea",
            "**fresh**",
            "wide only",
            "- leaf",
            "a  b",
            "[more](",
        ] {
            assert!(markdown.contains(kept), "{kept}: {markdown}");
        }
        for format in ["text", "markdown", "article", "headings", "tables"] {
            let read = data[format].to_string();
            assert!(
                !read.contains("secret ") && !read.contains("turned off"),
                "{read}"
            );
        }
        assert!(!markdown.contains("- \n"), "{markdown}");
    }

    fn ask_for(service: &Service, route: &str, request: Value) -> (u16, Value) {
        match service.dispatch("POST", route, request, "") {
            Reply::Json(status, value) => (status, value),
            Reply::Bytes(..) => panic!("raw bytes nobody asked for"),
        }
    }

    #[test]
    fn supplied_html_is_read_without_what_its_styles_hide() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let mut request = ask();
        request["html"] = json!(PAGE);
        let service = Service::new(rt.handle());
        let (status, answer) = ask_for(&service, "parse", request);
        assert_eq!(status, 200, "{answer}");
        check(&answer["data"]);
    }

    #[test]
    fn a_loaded_page_is_read_as_it_stands_and_for_its_viewport() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        // The script hides and adds elements after the page was parsed.
        let page = PAGE
            .replace(
                "</body>",
                "<h2 id=late>secret late</h2><script>late.className='gone';\
             document.body.prepend(document.createElement('hr'))</script></body>",
            )
            .replace(
                "late.className",
                "document.getElementById('late').className",
            );
        let routes = vec![("/", Route::html(&page))];
        let server = rt.block_on(FixtureServer::start(routes)).unwrap();
        let service = Service::new(rt.handle());
        let mut request = ask();
        request["url"] = json!(server.url("/"));
        let (status, answer) = ask_for(&service, "scrape", request.clone());
        assert_eq!(status, 200, "{answer}");
        check(&answer["data"]);

        request["viewport"] = json!([500, 800]);
        let (_, answer) = ask_for(&service, "scrape", request);
        for format in ["text", "markdown", "article"] {
            let read = answer["data"][format].to_string();
            assert!(!read.contains("wide only"), "{read}");
        }
    }
}
