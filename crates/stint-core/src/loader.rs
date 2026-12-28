//! Loading a document: fetching it, parsing it as it arrives, and running
//! its scripts where the parser pauses for them.
//!
//! The parser is fed up to the end of each `</script>` tag, never past it,
//! and the scripts found there run before any more of the document is
//! parsed. That is what makes `document.write` land where the script wrote
//! it, and a script see the document as its reader saw it at that point.

use std::time::{Duration, Instant};

use bytes::Bytes;
use stint_dom::{Document, split_at_script_end};
use stint_js::JsError;
use stint_net::{Client, Destination, Request, Response};
use stint_webapi::{Level, ReadyState, Target};

use crate::options::Options;
use crate::outcome::{LoadOutcome, LoadState, Timings};
use crate::page::Page;
use crate::scripts::{Scripts, Stop, decode};

/// Load `url` and hand back the document its scripts left behind.
///
/// This runs on the calling thread, which becomes the isolate's: V8 has
/// thread affinity, so a page lives on the thread that loads it. The
/// network is asynchronous, and the load reaches it through `io`, waiting
/// only while bytes are on their way. Call it from a thread that is not
/// one of the runtime's, which it would starve: pass the handle of a
/// runtime that runs elsewhere.
///
pub fn load(io: &tokio::runtime::Handle, url: &str, options: &Options) -> LoadOutcome {
    load_inner(io, &document(url), options, None, false, |_| {})
}

/// Run a controller on the isolate thread before the live realm is released.
pub fn inspect(
    io: &tokio::runtime::Handle,
    url: &str,
    options: &Options,
    controller: impl FnOnce(&mut LivePage<'_>),
) -> LoadOutcome {
    load_inner(io, &document(url), options, None, true, controller)
}

/// [`inspect`] with a client of the caller's, which keeps its cookies and
/// connections from one load to the next. The request may be a form's.
pub fn inspect_with(
    io: &tokio::runtime::Handle,
    request: &Request,
    options: &Options,
    client: &Client,
    controller: impl FnOnce(&mut LivePage<'_>),
) -> LoadOutcome {
    load_inner(io, request, options, Some(client), true, controller)
}

/// A sequence of loads sharing one transport, connection pool and cookie jar.
pub struct Batch<'a> {
    io: &'a tokio::runtime::Handle,
    options: &'a Options,
    client: Result<Client, stint_net::NetError>,
}

impl<'a> Batch<'a> {
    pub fn new(io: &'a tokio::runtime::Handle, options: &'a Options) -> Self {
        Self {
            io,
            options,
            client: Client::new(options.identity.clone(), &options.network),
        }
    }
    pub fn load(&self, url: &str) -> LoadOutcome {
        match &self.client {
            Ok(client) => load_inner(
                self.io,
                &document(url),
                self.options,
                Some(client),
                false,
                |_| {},
            ),
            Err(error) => LoadOutcome::failed(url, error.to_string()),
        }
    }
}

fn document(url: &str) -> Request {
    Request::new(url, Destination::Document)
}

fn load_inner(
    io: &tokio::runtime::Handle,
    request: &Request,
    options: &Options,
    shared: Option<&Client>,
    live: bool,
    controller: impl FnOnce(&mut LivePage<'_>),
) -> LoadOutcome {
    let url = request.url();
    let started = Instant::now();
    tracing::debug!(url, "loading");
    let client = match shared.cloned().map_or_else(
        || Client::new(options.identity.clone(), &options.network),
        Ok,
    ) {
        Ok(client) => client,
        Err(error) => return LoadOutcome::failed(url, error.to_string()),
    };
    if url == "about:blank" {
        let mut outcome = LoadOutcome::failed(url, "");
        outcome.state = LoadState::Loaded;
        outcome.error = None;
        outcome.mime = Some("text/html".into());
        let mut page = match Page::new(url, &options.identity, options.budget, started) {
            Ok(page) => page,
            Err(e) => return LoadOutcome::failed(url, e.to_string()),
        };
        configure(&mut page, options, &client);
        page.world(|w| w.feed(b"<html><head></head><body></body></html>"));
        return LivePage {
            page,
            client: &client,
            io,
            options,
            started,
            outcome,
            response_headers: Vec::new(),
            response_body: None,
            stopped: None,
        }
        .finish(controller);
    }
    let response = io.block_on(async {
        tokio::time::timeout(
            options.budget.remaining(started.elapsed()),
            client.send(request),
        )
        .await
    });
    let mut response = match response {
        Err(_) => return LoadOutcome::failed(url, "timed out waiting for the document"),
        Ok(Err(error)) => return LoadOutcome::failed(url, error.to_string()),
        Ok(Ok(response)) => response,
    };
    let mut outcome = LoadOutcome {
        url: response.url().to_owned(),
        status: Some(response.status()),
        mime: response.mime().map(str::to_owned),
        bytes: 0,
        state: LoadState::Loaded,
        error: None,
        document: Document::new(),
        console: Vec::new(),
        timings: Timings {
            response: Some(started.elapsed()),
            ..Timings::default()
        },
        scripts: 0,
        api_calls: Vec::new(),
        challenge: matches!(
            response.header("x-amzn-waf-action"),
            Some("challenge" | "captcha")
        ) || response.header("cf-mitigated") == Some("challenge"),
        timers: 0,
    };
    // Skip isolate and binding setup only for complete, script-free documents.
    // Carry the first chunk forward unchanged on a miss, keeping parser order.
    let mut prefetched = None;
    let mut preload = None;
    if !live
        && options.init_scripts.is_empty()
        && response.is_ok()
        && is_html(response.mime()) == Some(true)
        && let Some(len) = response
            .content_length()
            .filter(|n| *n <= 65536 && *n <= options.budget.max_bytes as u64)
    {
        let chunk = io.block_on(async {
            tokio::time::timeout(
                options.budget.remaining(started.elapsed()),
                response.body_mut().chunk(),
            )
            .await
        });
        match chunk {
            Ok(Some(Ok(bytes))) => {
                if bytes.len() as u64 == len
                    && (!options.scripts
                        || !bytes.windows(7).any(|s| s.eq_ignore_ascii_case(b"<script")))
                {
                    let parsed = stint_dom::parse_html(&bytes);
                    if (parsed.scripts.is_empty() || !options.scripts)
                        && started.elapsed() < options.budget.timeout
                    {
                        outcome.document = parsed.document;
                        outcome.bytes = bytes.len();
                        outcome.timings.interactive = Some(started.elapsed());
                        outcome.timings.load = Some(started.elapsed());
                        return outcome;
                    }
                }
                if options.scripts
                    && options.budget.max_scripts > 0
                    && bytes.len() as u64 == len
                    && started.elapsed() < options.budget.timeout
                    && bytes.windows(6).any(|w| w.eq_ignore_ascii_case(b"module"))
                {
                    preload = crate::scripts::Preload::start(&bytes, &outcome.url, &client, io);
                }
                prefetched = Some(Read::Data(bytes));
            }
            Ok(Some(Err(e))) => {
                prefetched = Some(Read::Failed(format!("the document stopped arriving: {e}")))
            }
            Ok(None) => prefetched = Some(Read::End),
            Err(_) => {
                prefetched = Some(Read::Failed("timed out while reading the document".into()))
            }
        }
    }
    let mut page = match Page::new(&outcome.url, &options.identity, options.budget, started) {
        Ok(page) => page,
        Err(error) => return LoadOutcome::failed(&outcome.url, error.to_string()),
    };
    page.preload = preload;
    configure(&mut page, options, &client);
    if response.status() >= 400 {
        let status = response.status();
        page.log(
            Level::Error,
            format!("Failed to load resource: the server responded with a status of {status}"),
        );
    }
    let mut loading = LivePage {
        page,
        client: &client,
        io,
        options,
        started,
        outcome,
        response_headers: if live {
            response.headers().to_vec()
        } else {
            vec![]
        },
        response_body: live.then(Vec::new),
        stopped: None,
    };
    // A document whose type the server left out says what it is itself.
    let (way, first) = match is_html(response.mime()) {
        Some(html) => (if html { Way::Parse } else { Way::Show }, None),
        None => match loading.read(&mut response) {
            Read::Data(bytes) => {
                let way = if sniffs_html(&bytes) {
                    Way::Parse
                } else {
                    Way::Show
                };
                (way, Some(bytes))
            }
            Read::End => (Way::Show, None),
            Read::Failed(error) => {
                loading.cut_short(error);
                (Way::Show, None)
            }
        },
    };
    loading.read_document(
        &mut response,
        way,
        prefetched.or_else(|| first.map(Read::Data)),
    );
    loading.finish(controller)
}

/// A client's jar, as `document.cookie` uses it.
struct ScriptCookies(stint_net::Jar);

impl stint_webapi::cookies::Cookies for ScriptCookies {
    fn read(&self, url: &str) -> String {
        self.0.visible(url)
    }
    fn write(&self, url: &str, cookie: &str) {
        self.0.set_from_script(url, cookie);
    }
}

fn configure(page: &mut Page, options: &Options, client: &Client) {
    page.start_watchdog();
    if let Some(jar) = client.cookies() {
        let cookies = std::sync::Arc::new(ScriptCookies(jar.clone()));
        page.world(|w| w.cookies = Some(cookies));
    }
    if let Some(storage) = &options.storage {
        page.world(|w| w.storage = storage.clone());
    }
    if let Some(viewport) = options.viewport {
        page.world(|w| w.viewport = viewport);
        page.expose_version();
    }
    if options.scripts {
        for source in &options.init_scripts {
            if let Err(e) = page.eval(source, "<init>") {
                page.log(Level::Uncaught, e.describe());
                if e.terminated {
                    break;
                }
            }
        }
    }
}

/// Whether a document of this MIME type is parsed as HTML. `None` when the
/// server said nothing, and the document itself has to say.
fn is_html(mime: Option<&str>) -> Option<bool> {
    let mime = mime?.split(';').next().unwrap_or_default().trim();
    Some(
        mime.eq_ignore_ascii_case("text/html")
            || mime.eq_ignore_ascii_case("application/xhtml+xml"),
    )
}

/// Whether a document that begins with these bytes is HTML, as browsers
/// sniff one whose type was left out: markup begins with a tag, a comment,
/// a doctype or a processing instruction.
fn sniffs_html(bytes: &[u8]) -> bool {
    let text = String::from_utf8_lossy(bytes);
    let rest = text.trim_start_matches(['\u{feff}', '\n', '\r', '\t', ' ', '\x0c']);
    let Some(after) = rest.strip_prefix('<') else {
        return false;
    };
    match after.chars().next() {
        Some('!' | '?' | '/') => true,
        Some(letter) => letter.is_ascii_alphabetic(),
        None => false,
    }
}

/// What to do with a document as it arrives.
#[derive(Clone, Copy)]
enum Way {
    /// Parse it, running its scripts.
    Parse,
    /// Show it as its text.
    Show,
}

/// What the next read of the body brought.
enum Read {
    Data(Bytes),
    End,
    Failed(String),
}

pub struct LivePage<'a> {
    page: Page,
    client: &'a Client,
    io: &'a tokio::runtime::Handle,
    options: &'a Options,
    started: Instant,
    outcome: LoadOutcome,
    response_headers: Vec<(String, String)>,
    response_body: Option<Vec<u8>>,
    /// Set once scripts no longer run.
    stopped: Option<Stop>,
}

impl LivePage<'_> {
    pub fn url(&self) -> &str {
        &self.outcome.url
    }
    /// Fetch anonymous snapshot resources on demand. Styles are passed back
    /// into the page for layout, so only same-origin CSS is readable.
    pub fn snapshot_assets(&self, urls: Vec<String>, kind: Destination) -> Vec<(String, Vec<u8>)> {
        let mut result = Vec::new();
        if urls.is_empty() || !matches!(kind, Destination::Style | Destination::Image) {
            return result;
        }
        let Ok(base) = url::Url::parse(self.url()) else {
            return result;
        };
        let Ok(client) = self.client.anonymous() else {
            return result;
        };
        self.io.block_on(async {
            let _ = tokio::time::timeout(Duration::from_secs(4), async {
                let mut remaining = if kind == Destination::Style {
                    512 * 1024
                } else {
                    16 * 1024 * 1024
                };
                for src in urls.into_iter().take(32) {
                    let Ok(url) = base.join(&src) else { continue };
                    if !matches!(url.scheme(), "http" | "https")
                        || !url.username().is_empty()
                        || url.password().is_some()
                        || (base.scheme() == "https" && url.scheme() == "http")
                        || (kind == Destination::Style && base.origin() != url.origin())
                    {
                        continue;
                    }
                    let req = Request::new(url.as_str(), kind).with_referrer(self.url());
                    let Ok(resp) = client.send(&req).await else {
                        continue;
                    };
                    if !resp.is_ok()
                        || (kind == Destination::Style && resp.mime() != Some("text/css"))
                    {
                        continue;
                    }
                    let Ok(data) = resp.bytes(Some(remaining.min(8 * 1024 * 1024))).await else {
                        continue;
                    };
                    remaining -= data.len();
                    result.push((src, data));
                    if remaining == 0 {
                        break;
                    }
                }
            })
            .await;
        });
        result
    }
    pub fn resize(&mut self, size: (u32, u32)) {
        self.page.world(|w| w.viewport = size);
    }
    pub fn response_headers(&self) -> &[(String, String)] {
        &self.response_headers
    }
    pub fn response_body(&self) -> Option<&[u8]> {
        self.response_body.as_deref()
    }
    pub fn status(&self) -> Option<u16> {
        self.outcome.status
    }
    /// What the page has requested so far, if the load is traced.
    pub fn api_calls(&self) -> &[crate::resources::ApiCall] {
        &self.outcome.api_calls
    }
    pub fn text(&mut self) -> String {
        self.page
            .world(|w| w.with_document(|d| stint_dom::to_text(d, None)))
    }
    /// Inspect a consistent DOM on its isolate thread.
    pub fn with_document<R>(&mut self, inspect: impl FnOnce(&Document) -> R) -> R {
        self.page.world(|world| world.with_document(inspect))
    }
    pub fn describe(&mut self, id: &str) -> Option<(stint_dom::NodeKey, u8, String)> {
        self.page.describe(id)
    }
    pub fn resolve(&mut self, key: stint_dom::NodeKey, id: &str) -> Option<()> {
        self.page.resolve(key, id)
    }
    pub fn release(&mut self, id: &str) {
        self.page.world(|w| {
            w.handles.remove(id);
        });
    }
    pub fn html(&mut self) -> String {
        self.page
            .world(|w| w.with_document(|doc| stint_dom::to_html(doc, None)))
    }
    /// The document with its elements numbered, for a renderer to measure.
    pub fn marked_html(&mut self) -> String {
        self.page
            .world(|w| w.with_document(stint_dom::to_marked_html))
    }
    pub fn evaluate(
        &mut self,
        source: &str,
        wait: bool,
        by_value: bool,
    ) -> Result<stint_js::JsValue, JsError> {
        self.call(source, None, wait, by_value, None)
    }
    /// Apply a function to retained V8 handles or evaluate a script directly.
    pub fn call(
        &mut self,
        source: &str,
        arguments: Option<&[String]>,
        wait: bool,
        by_value: bool,
        retain: Option<&str>,
    ) -> Result<stint_js::JsValue, JsError> {
        if self.stopped.is_some() {
            return Err(JsError::terminated());
        }
        self.started = Instant::now();
        self.page.restart_watchdog(self.started);
        let result = self.page.begin_evaluation(source, arguments, wait);
        if matches!(&result,Err(e) if e.terminated) {
            self.stopped = Some(Stop::Terminated);
        }
        let result = result?;
        self.run_timers(wait.then_some(&result), Duration::ZERO);
        if self.stopped.is_some() {
            return Err(JsError::terminated());
        }
        self.page.finish_evaluation(result, wait, by_value, retain)
    }
    /// Keep running the page's timers and requests for up to `time`, or until
    /// it has none left.
    pub fn wait(&mut self, time: Duration) {
        if self.stopped.is_some() {
            return;
        }
        self.started = Instant::now();
        self.page.restart_watchdog(self.started);
        self.run_timers(None, time);
    }
    fn scripts(&mut self) -> Scripts<'_> {
        Scripts::new(&mut self.page, self.client, self.io)
    }

    /// Run scripts until there are none ready, unless the load runs none
    /// or they were stopped.
    fn run(&mut self, run: impl FnOnce(&mut Scripts<'_>) -> Result<(), Stop>) {
        if self.options.scripts
            && self.stopped.is_none()
            && let Err(stop) = run(&mut self.scripts())
        {
            self.stopped = Some(stop);
        }
    }

    /// Note that V8 stopped a listener, when it did.
    fn note(&mut self, fired: Result<bool, JsError>) {
        if fired.is_err_and(|error| error.terminated) {
            self.stopped = Some(Stop::Terminated);
        }
    }

    /// Read the body for as long as the budget allows.
    fn read(&mut self, response: &mut Response) -> Read {
        let remaining = self.options.budget.remaining(self.started.elapsed());
        if remaining.is_zero() {
            return Read::Failed("timed out while reading the document".into());
        }
        let chunk = self
            .io
            .block_on(async { tokio::time::timeout(remaining, response.body_mut().chunk()).await });
        match chunk {
            Err(_) => Read::Failed("timed out while reading the document".to_owned()),
            Ok(None) => Read::End,
            Ok(Some(Err(error))) => Read::Failed(format!("the document stopped arriving: {error}")),
            Ok(Some(Ok(bytes))) => Read::Data(bytes),
        }
    }

    /// Note that the document is incomplete, and why.
    fn cut_short(&mut self, error: String) {
        self.page
            .log(Level::Error, format!("The document was cut short: {error}"));
        self.outcome.error = Some(error);
    }

    /// Read the rest of the document until it has all arrived or the budget
    /// ran out, doing with it as `way` says. `first` is bytes already read.
    fn read_document(&mut self, response: &mut Response, way: Way, first: Option<Read>) {
        let max_bytes = self.options.budget.max_bytes;
        let mut pending = Vec::new();
        let mut first = first;
        let mut eof = false;
        loop {
            if self.started.elapsed() >= self.options.budget.timeout {
                if self.outcome.error.is_none() {
                    self.cut_short("timed out while parsing the document".into());
                }
                return;
            }
            if matches!(way, Way::Parse) {
                // Parser scripts run where they are, and hold the parser up.
                self.run(|scripts| scripts.parser().and_then(|()| scripts.queued(false)));
                if eof && pending.is_empty() {
                    return;
                }
            }
            if !eof {
                match first.take().unwrap_or_else(|| self.read(response)) {
                    Read::Data(bytes) => {
                        let fits = (max_bytes - self.outcome.bytes).min(bytes.len());
                        if let Some(body) = &mut self.response_body {
                            body.extend_from_slice(&bytes[..fits]);
                        }
                        pending.extend_from_slice(&bytes[..fits]);
                        self.outcome.bytes += fits;
                        if fits < bytes.len() {
                            self.cut_short(format!(
                                "more than the {max_bytes} bytes one page may read"
                            ));
                            eof = true;
                        }
                    }
                    Read::End => eof = true,
                    Read::Failed(error) => {
                        self.cut_short(error);
                        eof = true;
                    }
                }
            }
            match way {
                Way::Parse => {
                    // Up to the end of the next `</script>`, never past
                    // it. What is left once none is coming any more, at the
                    // end of the document, is all the parser's.
                    let (feed, script_end) = split_at_script_end(&pending);
                    let feed = if eof && !script_end {
                        pending.len()
                    } else {
                        feed
                    };
                    if feed == 0 && !eof {
                        // Nothing is ready; more has to arrive first.
                        continue;
                    }
                    if feed > 0 {
                        let chunk: Vec<u8> = pending.drain(..feed).collect();
                        self.page.world(|world| world.feed(&chunk));
                    }
                    // What scripts inserted runs once the parser has moved
                    // past where it was inserted, as a browser's does.
                    self.run(|scripts| scripts.queued(true));
                }
                Way::Show => {
                    if eof {
                        let html = plain_document(&decode(&pending));
                        self.page.world(|world| world.feed(html.as_bytes()));
                        return;
                    }
                }
            }
        }
    }

    /// Parse what is left, run what waited for the document, fire the load
    /// events, run what timers fall due, and hand everything back.
    fn finish(mut self, controller: impl FnOnce(&mut Self)) -> LoadOutcome {
        self.page.world(|world| {
            world.finish_parsing();
            world.set_ready_state(ReadyState::Interactive);
        });
        if self.options.scripts {
            self.run(|scripts| scripts.parser().and_then(|()| scripts.queued(true)));
        }
        self.settle();

        // Once scripts were stopped, nothing else of the page runs: not
        // the load events, and not the timers.
        if self.stopped.is_none() && self.started.elapsed() < self.options.budget.timeout {
            let document = Target::Node(self.page.world(|world| world.document_node()));
            let fired = self.page.fire(document, "DOMContentLoaded", true);
            self.outcome.timings.interactive = Some(self.started.elapsed());
            self.note(fired);
            self.page
                .world(|world| world.set_ready_state(ReadyState::Complete));
            if self.stopped.is_none() {
                let fired = self.page.fire(Target::Window, "load", false);
                self.note(fired);
            }
        }
        self.page
            .world(|world| world.set_ready_state(ReadyState::Complete));
        self.outcome.timings.load = Some(self.started.elapsed());
        self.settle();
        self.run_timers(None, self.options.settle);

        self.outcome.state = match (self.stopped, self.outcome.error.is_some()) {
            (Some(_), _) => LoadState::ScriptLimit,
            (None, true) => LoadState::Truncated,
            (None, false) => LoadState::Loaded,
        };
        self.outcome.scripts = self.page.scripts;
        controller(&mut self);
        let (document, console) = self.page.into_parts();
        self.outcome.document = document;
        self.outcome.console = console;
        tracing::debug!(
            url = %self.outcome.url,
            state = ?self.outcome.state,
            scripts = self.outcome.scripts,
            "loaded"
        );
        self.outcome
    }

    /// Let scripts run again if V8 stopped one, and say why scripts stopped.
    fn settle(&mut self) {
        if self.page.terminating() {
            self.page.resume();
            self.stopped = Some(Stop::Terminated);
        }
        let Some(stop) = self.stopped else {
            return;
        };
        if self.outcome.error.is_some() {
            return;
        }
        let budget = self.options.budget;
        let why = match stop {
            Stop::Limit => format!(
                "Stopped: a page may run at most {} scripts",
                budget.max_scripts
            ),
            Stop::Terminated if self.page.out_of_memory() => {
                "Stopped: a script used more memory than a page may".to_owned()
            }
            Stop::Terminated if self.started.elapsed() >= budget.timeout => format!(
                "Stopped: the load ran out of its {} ms",
                budget.timeout.as_millis()
            ),
            Stop::Terminated => format!(
                "Stopped: a script ran past the {} ms a page may spend on one",
                budget.script_time.as_millis()
            ),
        };
        self.page.log(Level::Error, why.clone());
        self.outcome.error = Some(why);
    }

    /// Run the timers that fall due, and what they queue, until the page is
    /// quiet, `settle` has passed, or the budget is spent.
    fn run_timers(
        &mut self,
        awaited: Option<&stint_webapi::evaluation::Evaluation>,
        settle: Duration,
    ) {
        let budget = self.options.budget;
        let until = Instant::now() + settle;
        let mut ran = 0;
        let mut imports = 0;
        let mut downloads = crate::resources::Downloads::default();
        while self.stopped.is_none() {
            if self.started.elapsed() >= budget.timeout {
                if downloads.active() {
                    self.stopped = Some(Stop::Terminated);
                }
                break;
            }
            if let Some(request) = self.page.world(|w| w.modules.pending.pop_front()) {
                imports += 1;
                if imports > budget.max_scripts {
                    self.stopped = Some(Stop::Limit);
                    break;
                }
                let source = stint_webapi::Source::External(request.url.clone());
                self.run(|scripts| scripts.module(source, Some(request)).map(|_| ()));
                continue;
            }
            if !downloads.start(&mut self.page, self.client, self.io) {
                self.stopped = Some(Stop::Limit);
                break;
            }
            if let Some((request, mut reply)) = downloads.poll() {
                if let Some(error) = reply.error.take() {
                    self.page.log(Level::Error, error);
                }
                // The report is of one origin's GET endpoints.
                if self.options.trace_api
                    && request.call.method == "GET"
                    && !request.call.cross_origin
                    && self.outcome.api_calls.len() < crate::resources::MAX_CALLS
                {
                    let origin = self.page.world(|w| w.origin());
                    self.outcome
                        .api_calls
                        .push(crate::resources::ApiCall::new(&origin, &request, &reply));
                }
                if let Err(e) = self.page.deliver(request, reply) {
                    if e.terminated {
                        self.stopped = Some(Stop::Terminated);
                        break;
                    }
                    self.page.log(Level::Uncaught, e.describe());
                }
                self.run(|scripts| scripts.queued(true));
                continue;
            }
            if self.options.timers && ran < budget.max_timers {
                let (due, stopped) = self.page.due_timers(1);
                ran += due;
                if stopped {
                    self.stopped = Some(Stop::Terminated);
                    break;
                }
                if due > 0 {
                    self.run(|scripts| scripts.queued(true));
                    continue;
                }
            }
            self.run(|scripts| scripts.queued(true));
            if self.page.world(|w| {
                !w.modules.pending.is_empty() || (!w.requests.is_empty() && !downloads.active())
            }) {
                continue;
            }
            if !downloads.active()
                && (!self.options.timers
                    || ran >= budget.max_timers
                    || (Instant::now() >= until && !awaited.is_some_and(|r| self.page.pending(r)))
                    || self.page.pending_timers() == 0)
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        self.outcome.timers = ran;
        self.settle();
    }
}

/// A document that shows `text` as a browser shows a text file: in one
/// `pre` element, with the URL as its title.
fn plain_document(text: &str) -> String {
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"></head>\
         <body><pre>{}</pre></body></html>",
        escape(text)
    )
}

/// Escape text for an HTML document.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for letter in text.chars() {
        match letter {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(letter),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_is_recognised_by_type_or_by_its_first_bytes() {
        assert_eq!(is_html(Some("text/html; charset=utf-8")), Some(true));
        assert_eq!(is_html(Some("Application/XHTML+XML")), Some(true));
        assert_eq!(is_html(Some("text/plain")), Some(false));
        assert_eq!(is_html(None), None);
        assert!(sniffs_html(b"<!DOCTYPE html><html>"));
        assert!(sniffs_html(b"\n  <!-- hi --><p>"));
        assert!(sniffs_html(b"<p>plain enough</p>"));
        assert!(sniffs_html(b"<?xml version=\"1.0\"?><a/>"));
        assert!(!sniffs_html(b"just words, <b>not markup</b>"));
        assert!(!sniffs_html(b"  3 < 4"));
        assert!(!sniffs_html(b""));
    }

    #[test]
    fn a_text_document_is_shown_as_its_text() {
        let html = plain_document("a < b & c\n  kept\n");
        assert!(html.contains("<pre>a &lt; b &amp; c\n  kept\n</pre>"));
    }
}
