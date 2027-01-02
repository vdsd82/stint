//! Loading a document: fetching it, parsing it as it arrives, and running
//! its scripts where the parser pauses for them.
//!
//! The parser is fed up to the end of each `</script>` tag, never past it,
//! and the scripts found there run before any more of the document is
//! parsed. That is what makes `document.write` land where the script wrote
//! it, and a script see the document as its reader saw it at that point.

use std::time::{Duration, Instant};

use bytes::Bytes;
use stint_dom::{Document, NodeKey, Styles, split_at_script_end};
use stint_js::JsError;
use stint_net::{Client, Destination, Request, Response};
use stint_webapi::resources::{Answered, Kept};
use stint_webapi::{ConsoleEntry, Level, ReadyState, Target, WorkerError, WorkerEvent, World};

use crate::frames::{MAX_DEPTH, MAX_FRAMES};
use crate::page::{Asked, Page};
use crate::service::{Making, News, Pages};
use crate::worker::{Pool, Said, Start};

use crate::options::{DEFAULT_VIEWPORT, Options, Stylesheets};
use crate::outcome::{LoadOutcome, LoadState, Timings};
use crate::scripts::{Scripts, Stop, decode};
use crate::styles::{Scripted, Sheets};

/// What a frame is to show, as its `iframe` asks for it.
enum ToLoad {
    /// The document its `srcdoc` holds.
    Written { html: String },
    /// The document at its `src`.
    At { url: String, referrer: String },
}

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
    load_inner(
        io,
        &document(url),
        options,
        None,
        false,
        None::<fn(&mut LivePage<'_>)>,
    )
}

/// Run a controller on the isolate thread before the live realm is released.
pub fn inspect(
    io: &tokio::runtime::Handle,
    url: &str,
    options: &Options,
    controller: impl FnOnce(&mut LivePage<'_>),
) -> LoadOutcome {
    load_inner(io, &document(url), options, None, true, Some(controller))
}

/// [`inspect`] with a client of the caller's, which keeps its cookies and
/// connections from one load to the next, and the answer it was given.
pub fn inspect_with(
    io: &tokio::runtime::Handle,
    request: &Request,
    options: &Options,
    client: &Client,
    arrived: Option<Arrived>,
    controller: impl FnOnce(&mut LivePage<'_>),
) -> LoadOutcome {
    load_from(
        io,
        request,
        options,
        Some(client),
        true,
        Some(controller),
        arrived,
    )
}

/// The answer to a request for a document, which is still to be read.
pub struct Arrived {
    started: Instant,
    response: stint_net::Response,
}

/// Ask for a document while the page before it stays. What comes is for
/// [`inspect_with`], unless it is a [file](Arrived::is_file).
pub fn ask(
    io: &tokio::runtime::Handle,
    request: &Request,
    options: &Options,
    client: &Client,
) -> Result<Arrived, String> {
    let started = Instant::now();
    let sent = async { tokio::time::timeout(options.budget.timeout, client.send(request)).await };
    match io.block_on(sent) {
        Err(_) => Err("timed out waiting for the document".into()),
        Ok(Err(error)) => Err(error.to_string()),
        Ok(Ok(response)) => Ok(Arrived { started, response }),
    }
}

impl Arrived {
    /// Whether a browser would save this rather than show it.
    pub fn is_file(&self) -> bool {
        is_file(self.response.status(), |name| self.response.header(name))
    }
    /// What the server calls it, or its address does.
    pub fn name(&self) -> String {
        let said = self.response.header("content-disposition");
        file_name(said, self.response.url(), self.response.mime())
    }
    pub fn url(&self) -> &str {
        self.response.url()
    }
    pub fn status(&self) -> u16 {
        self.response.status()
    }
    pub fn mime(&self) -> Option<&str> {
        self.response.mime()
    }
    /// How long it is, if the server says so.
    pub fn length(&self) -> Option<u64> {
        self.response.content_length()
    }
    /// Hand it on as it comes. It ends with an error past `most` bytes, and
    /// when `sink` has one.
    pub fn save(
        mut self,
        io: &tokio::runtime::Handle,
        most: u64,
        mut sink: impl FnMut(&[u8]) -> std::io::Result<()>,
    ) -> Result<u64, String> {
        let mut read = 0;
        // As long as it comes at all, it may take its time.
        let patience = Duration::from_secs(30);
        loop {
            let next = self.response.body_mut();
            let next = async { tokio::time::timeout(patience, next.chunk()).await };
            let bytes = match io.block_on(next) {
                Err(_) => return Err("The file stopped arriving".into()),
                Ok(None) => return Ok(read),
                Ok(Some(bytes)) => bytes.map_err(|e| e.to_string())?,
            };
            read += bytes.len() as u64;
            if read > most {
                return Err(format!("The file is larger than {most} bytes"));
            }
            sink(&bytes).map_err(|e| e.to_string())?;
        }
    }
}

/// Whether a browser would save an answer with these headers rather than
/// show it.
pub fn is_file<'a>(status: u16, header: impl Fn(&str) -> Option<&'a str>) -> bool {
    let first = |name: &str| {
        let value = header(name).and_then(|value| value.split(';').next());
        value.unwrap_or_default().trim().to_ascii_lowercase()
    };
    if first("content-disposition") == "attachment" {
        return true;
    }
    let mime = first("content-type");
    // What is text by another name is shown.
    let shown = [
        "json",
        "xml",
        "script",
        "yaml",
        "text",
        "graphql",
        "toml",
        "sql",
        "x-www-form",
    ];
    mime.starts_with("application/")
        && (200..300).contains(&status)
        && !shown.iter().any(|kind| mime.contains(kind))
}

/// A name to save a file under: the one a `Content-Disposition` gives it,
/// or the last part of its address. It is never a path, nor hidden.
pub fn file_name(said: Option<&str>, url: &str, mime: Option<&str>) -> String {
    let decode = |text: &str| {
        let plain = text.replace('+', "%2B").replace('&', "%26");
        let pair = format!("n={plain}");
        let (_, text) = url::form_urlencoded::parse(pair.as_bytes()).next()?;
        Some(text.into_owned())
    };
    let given = said.and_then(|said| {
        // Semicolons part it, but for those between quotes.
        let mut quoted = false;
        let parts: Vec<&str> = said
            .split(|c| {
                quoted ^= c == '"';
                c == ';' && !quoted
            })
            .collect();
        let find = |name: &str| {
            parts.iter().find_map(|part| {
                let (key, value) = part.split_once('=')?;
                let value = value.trim().trim_matches('"').replace("\\\"", "\"");
                key.trim().eq_ignore_ascii_case(name).then_some(value)
            })
        };
        let long = find("filename*").and_then(|value| {
            let (charset, rest) = value.split_once('\'')?;
            let (_, text) = rest.split_once('\'')?;
            charset
                .eq_ignore_ascii_case("utf-8")
                .then(|| decode(text))?
        });
        long.or_else(|| find("filename"))
    });
    let named = given.filter(|name| !name.trim().is_empty()).or_else(|| {
        let url = url::Url::parse(url).ok()?;
        decode(url.path_segments()?.next_back()?)
    });
    safe_name(&named.unwrap_or_default()).unwrap_or_else(|| {
        match mime {
            Some("application/pdf") => "download.pdf",
            Some("application/zip") => "download.zip",
            Some("text/csv") => "download.csv",
            _ => "download",
        }
        .into()
    })
}

/// What is left of a name to save a file under, if anything: no path, and
/// nothing a file system minds.
pub fn safe_name(name: &str) -> Option<String> {
    let name = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let name: String = name
        .chars()
        .map(|c| {
            if c.is_control() || r#"<>:"|?*"#.contains(c) {
                '_'
            } else {
                c
            }
        })
        .take(120)
        .collect();
    let name = name.trim().trim_start_matches('.').trim_end_matches('.');
    (!name.is_empty()).then(|| name.into())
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
        self.load_asking(url, None::<fn(&mut LivePage<'_>)>)
    }

    /// Load a page, and ask it something once it has loaded.
    pub fn load_asking(
        &self,
        url: &str,
        ask: Option<impl FnOnce(&mut LivePage<'_>)>,
    ) -> LoadOutcome {
        match &self.client {
            Ok(client) => load_inner(
                self.io,
                &document(url),
                self.options,
                Some(client),
                false,
                ask,
            ),
            Err(error) => LoadOutcome::failed(url, error.to_string()),
        }
    }

    /// The cookies the loads share.
    pub fn cookies(&self) -> Option<&stint_net::Jar> {
        self.client.as_ref().ok()?.cookies()
    }
}

fn document(url: &str) -> Request {
    Request::new(url, Destination::Document)
}

/// The request for what the page at `from` is left for.
///
/// A script alone can post a form to another site. As in a browser, the
/// cookies that `SameSite` keeps from other sites do not go with it.
pub fn request_for(to: stint_webapi::Leaving, from: &str, destination: Destination) -> Request {
    let origin = |url: &str| url::Url::parse(url).map(|url| url.origin()).ok();
    let request = Request::new(&*to.url, destination).with_referrer(from);
    let Some((mime, data)) = to.body else {
        return request;
    };
    let request = if origin(from) == origin(&to.url) {
        request
    } else {
        request.with_credentials(stint_net::Credentials::OtherOrigin)
    };
    request.with_header("content-type", mime).with_body(data)
}

/// How many times in a row a page may be left for another as it loads.
const MAX_MOVES: usize = 10;

/// How many documents the frames of one page may show, one after another:
/// what is left of each stays until the page has gone.
const MAX_DOCUMENTS: u64 = 400;

/// Load a page, and in its place the one its scripts or its `refresh` leave
/// it for, all within one budget.
fn load_inner(
    io: &tokio::runtime::Handle,
    request: &Request,
    options: &Options,
    shared: Option<&Client>,
    live: bool,
    controller: Option<impl FnOnce(&mut LivePage<'_>)>,
) -> LoadOutcome {
    load_from(io, request, options, shared, live, controller, None)
}

/// The same, from an answer that may have come already.
fn load_from(
    io: &tokio::runtime::Handle,
    request: &Request,
    options: &Options,
    shared: Option<&Client>,
    live: bool,
    mut controller: Option<impl FnOnce(&mut LivePage<'_>)>,
    mut arrived: Option<Arrived>,
) -> LoadOutcome {
    let started = arrived.as_ref().map_or_else(Instant::now, |a| a.started);
    let client = match shared.cloned().map_or_else(
        || Client::new(options.identity.clone(), &options.network),
        Ok,
    ) {
        Ok(client) => client,
        Err(error) => return LoadOutcome::failed(request.url(), error.to_string()),
    };
    let mut next = None;
    let mut moves = MAX_MOVES;
    loop {
        let request = next.as_ref().unwrap_or(request);
        let site = (io, &client, started, moves > 0);
        match load_one(
            site,
            request,
            options,
            live,
            &mut controller,
            arrived.take(),
        ) {
            Ending::Loaded(outcome) => return *outcome,
            Ending::Left(from, to) => {
                next = Some(request_for(to, &from, Destination::Document));
                moves -= 1;
            }
        }
    }
}

/// What came of loading one page.
enum Ending {
    Loaded(Box<LoadOutcome>),
    /// The page of this address was left for that one before it was done.
    Left(String, stint_webapi::Leaving),
}

impl From<LoadOutcome> for Ending {
    fn from(outcome: LoadOutcome) -> Self {
        Self::Loaded(Box::new(outcome))
    }
}

fn load_one(
    (io, client, started, may_leave): (&tokio::runtime::Handle, &Client, Instant, bool),
    request: &Request,
    options: &Options,
    live: bool,
    controller: &mut Option<impl FnOnce(&mut LivePage<'_>)>,
    arrived: Option<Arrived>,
) -> Ending {
    let url = request.url();
    let asked = controller.is_some();
    tracing::debug!(url, "loading");
    if url == "about:blank" {
        let mut outcome = LoadOutcome::failed(url, "");
        outcome.state = LoadState::Loaded;
        outcome.error = None;
        outcome.mime = Some("text/html".into());
        let mut page = match Page::new(url, &options.identity, options.budget, started) {
            Ok(page) => page,
            Err(e) => return LoadOutcome::failed(url, e.to_string()).into(),
        };
        let services = configure(&mut page, options, client, io, started);
        page.world(|w| w.feed(b"<html><head></head><body></body></html>"));
        return LivePage {
            page,
            client,
            io,
            options,
            started,
            outcome,
            response_headers: Vec::new(),
            response_body: None,
            stopped: None,
            frames_changed: false,
            late_loads: Vec::new(),
            coming: false,
            workers: Pool::default(),
            downloads: Default::default(),
            may_leave: false,
            looked_after: false,
            rewritten: false,
            begun: Default::default(),
            within: 0,
            held: false,
            moved: Vec::new(),
            services,
            sheets: Sheets::default(),
            live,
        }
        .finish(controller);
    }
    let response = match arrived {
        Some(arrived) => Ok(Ok(arrived.response)),
        None => io.block_on(async {
            tokio::time::timeout(
                options.budget.remaining(started.elapsed()),
                client.send(request),
            )
            .await
        }),
    };
    let mut response = match response {
        Err(_) => return LoadOutcome::failed(url, "timed out waiting for the document").into(),
        Ok(Err(error)) => return LoadOutcome::failed(url, error.to_string()).into(),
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
        script_errors: 0,
        api_calls: Vec::new(),
        challenge: matches!(
            response.header("x-amzn-waf-action"),
            Some("challenge" | "captcha")
        ) || response.header("cf-mitigated") == Some("challenge"),
        timers: 0,
        pending_timers: 0,
        frames: Vec::new(),
        unmet: None,
        styles: Styles::default(),
    };
    // Skip isolate and binding setup only for complete, script-free documents.
    // Carry the first chunk forward unchanged on a miss, keeping parser order.
    let mut prefetched = None;
    let mut ahead = crate::ahead::Ahead::default();
    if !live
        && !asked
        && options.init_scripts.is_empty()
        && options.wait_for.is_none()
        && (response.is_ok() || is_bot_check_status(response.status()))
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
                if is_bot_check_page(response.status(), &bytes) {
                    outcome.challenge = true;
                }
                if bytes.len() as u64 == len
                    && (!options.scripts
                        || !bytes.windows(7).any(|s| s.eq_ignore_ascii_case(b"<script")))
                    // One with a `refresh` may be left for another.
                    && !bytes.windows(7).any(|s| s.eq_ignore_ascii_case(b"refresh"))
                    // A document with an `iframe` has frames to show.
                    && (!options.frames
                        || !bytes.windows(7).any(|s| s.eq_ignore_ascii_case(b"<iframe")))
                {
                    let parsed = stint_dom::parse_html(&bytes);
                    if (parsed.scripts.is_empty() && !body_has_handler(&parsed.document)
                        || !options.scripts)
                        && started.elapsed() < options.budget.timeout
                    {
                        outcome.document = parsed.document;
                        let interactive = started.elapsed();
                        outcome.bytes = bytes.len();
                        outcome.timings.interactive = Some(interactive);
                        outcome.timings.load = Some(interactive);
                        if options.stylesheets != Stylesheets::Skip {
                            let mut said = Vec::new();
                            outcome.styles = Sheets::default().read(
                                &outcome.document,
                                &Scripted::default(),
                                &crate::styles::Site {
                                    base: &outcome.url,
                                    viewport: options.viewport.unwrap_or(DEFAULT_VIEWPORT),
                                    client,
                                    io,
                                    left: options.budget.remaining(started.elapsed()),
                                },
                                options.stylesheets == Stylesheets::All,
                                &mut said,
                            );
                            outcome
                                .console
                                .extend(said.into_iter().map(|text| ConsoleEntry {
                                    level: Level::Error,
                                    text,
                                }));
                        }
                        return outcome.into();
                    }
                }
                if options.scripts
                    && options.budget.max_scripts > 0
                    && bytes.len() as u64 == len
                    && started.elapsed() < options.budget.timeout
                {
                    // These may come while the isolate is made.
                    let page = &outcome.url;
                    for (url, module) in crate::ahead::Scan::new(page).read(&bytes) {
                        ahead.ask(client, io, options.budget, page, &url, module);
                    }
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
        Err(error) => return LoadOutcome::failed(&outcome.url, error.to_string()).into(),
    };
    page.ahead = ahead;
    if let Some(referer) = request.referer() {
        page.world(|world| world.referrer = referer);
    }
    let services = configure(&mut page, options, client, io, started);
    if response.status() >= 400 {
        let status = response.status();
        page.log(
            Level::Error,
            format!("Failed to load resource: the server responded with a status of {status}"),
        );
    }
    let mut loading = LivePage {
        page,
        client,
        io,
        options,
        started,
        outcome,
        response_headers: if live {
            response.headers().to_vec()
        } else {
            vec![]
        },
        response_body: (live || options.scripts).then(Vec::new),
        stopped: None,
        frames_changed: false,
        late_loads: Vec::new(),
        coming: false,
        workers: Pool::default(),
        may_leave,
        looked_after: false,
        rewritten: false,
        begun: Default::default(),
        within: 0,
        held: false,
        moved: Vec::new(),
        downloads: Default::default(),
        services,
        sheets: Sheets::default(),
        live,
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
        0,
        way,
        prefetched.or_else(|| first.map(Read::Data)),
        |page| page.read(&mut response),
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

pub(crate) fn configure_network(
    world: &mut stint_webapi::World,
    client: &Client,
    io: &tokio::runtime::Handle,
    budget: crate::Budget,
    started: Instant,
    workers: Option<std::sync::Arc<crate::service::Shared>>,
) {
    let settings = client.options();
    // A direct transport cannot honor a required proxy or host policy.
    world.sockets_allowed = !matches!(settings.proxy, stint_net::ProxySetting::Url(_))
        && !settings.robots
        && settings.rate_limit.is_none()
        && settings.replay.is_none();
    world.socket_rules = stint_webapi::SocketRules {
        refused: settings.public_only.then_some(stint_net::is_private),
        authorities: settings.authorities.clone(),
        insecure: settings.insecure,
    };
    let network = client.clone();
    let runtime = io.clone();

    let calls = std::sync::atomic::AtomicUsize::new(0);
    world.sync_request = Some(std::sync::Arc::new(move |mut call, page, origin| {
        if calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed) >= budget.max_scripts {
            return None;
        }
        let timeout = budget.remaining(started.elapsed()).min(budget.script_time);
        let image = call.image;
        // A picture is not worth the script that waits for it.
        let timeout = if image {
            timeout.min(Duration::from_millis(1500))
        } else {
            timeout
        };
        if let Some(Kept::Blob(blob)) = call.stored.take_if(|_| image) {
            return Some(Answered::Image(blob.bytes));
        }
        let reply = if let Some(kept) = call.stored.take() {
            crate::resources::answer(kept, &call.url).ok()?
        } else {
            runtime.block_on(async {
                tokio::time::timeout(
                    timeout,
                    crate::service::send(
                        workers.as_deref(),
                        &network,
                        None,
                        call,
                        crate::scripts::Site {
                            url: &page,
                            origin: &origin,
                        },
                        budget.max_bytes,
                        None,
                    ),
                )
                .await
                .ok()?
                .ok()
            })?
        };
        if image {
            return Some(Answered::Image(reply.bytes));
        }
        let text = serde_json::json!([reply.status, reply.text, reply.url, reply.headers]);
        Some(Answered::Text(text.to_string()))
    }));
}
fn configure(
    page: &mut Page,
    options: &Options,
    client: &Client,
    io: &tokio::runtime::Handle,
    started: Instant,
) -> Pages {
    let mut services = Pages::new(
        options
            .service_workers
            .as_ref()
            .filter(|_| options.scripts && options.workers),
    );
    page.set_timezone(options.timezone.as_deref());
    page.start_watchdog();
    equip(page, &services, 0, options, client, io, started);
    if let Some(storage) = &options.storage {
        page.world(|w| w.storage = storage.clone());
    }
    if let Some(viewport) = options.viewport {
        page.world(|w| w.viewport = viewport);
    }
    enter(page, &mut services, 0, options, client, io, started);
    start_scripts(page, 0, options);
    services
}

/// Give the document of a frame what the network and the session have for
/// it.
fn equip(
    page: &mut Page,
    services: &Pages,
    frame: usize,
    options: &Options,
    client: &Client,
    io: &tokio::runtime::Handle,
    started: Instant,
) {
    let cookies = client.cookies().map(|jar| {
        std::sync::Arc::new(ScriptCookies(jar.clone()))
            as std::sync::Arc<dyn stint_webapi::cookies::Cookies>
    });
    page.world_in(frame, |world| {
        configure_network(
            world,
            client,
            io,
            options.budget,
            started,
            services.shared(),
        );
        world.workers_allowed = options.workers;
        world.cookies = cookies;
    });
}

/// Run in a frame's new document what comes before its own scripts.
fn start_scripts(page: &mut Page, frame: usize, options: &Options) {
    if options.viewport.is_some() {
        page.expose_version(frame);
    }
    if !options.scripts {
        return;
    }
    for source in &options.init_scripts {
        if let Err(e) = page.eval_in(frame, source, "<init>") {
            page.log_in(frame, Level::Uncaught, e.describe());
            if e.terminated {
                break;
            }
        }
    }
}

/// Give the document of a frame its place among the pages that service
/// workers serve.
fn enter(
    page: &mut Page,
    services: &mut Pages,
    frame: usize,
    options: &Options,
    client: &Client,
    io: &tokio::runtime::Handle,
    started: Instant,
) {
    let making = Making {
        options: page.said_of(frame),
        budget: options.budget,
        started,
        timers: options.timers,
        cookies: page.world_in(frame, |world| world.cookies.clone()),
        storage: page.world_in(frame, |world| world.storage.clone()),
        client: client.clone(),
        io: io.clone(),
    };
    if let Some((id, container)) = services.enter(frame, making) {
        page.serve(frame, id, container);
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

/// Whether a refused document is a bot check that asks a visitor to prove
/// they are human, such as the PerimeterX page that Bloomberg serves with a
/// 403. Stint does not solve these; it reports them as a challenge.
fn is_bot_check_status(status: u16) -> bool {
    matches!(status, 403 | 429)
}

const MARKERS: &[&[u8]] = &[
    b"px-captcha",
    b"are you a robot?",
    b"verify you are human",
    b"unusual traffic from your computer network",
];

fn is_bot_check_page(status: u16, body: &[u8]) -> bool {
    is_bot_check_status(status)
        && MARKERS.iter().any(|marker| {
            body.windows(marker.len())
                .any(|window| window.eq_ignore_ascii_case(marker))
        })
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

/// How long reading a live page's text may wait for its stylesheets.
const MAX_STYLE_WAIT: Duration = Duration::from_secs(5);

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
    /// Whether a frame may have come to show another since they were last
    /// looked after.
    frames_changed: bool,
    /// The `iframe`s that were refused a frame, in the frame showing each,
    /// whose `load` is still to fire: once the script that made them is
    /// done, as a browser's does.
    late_loads: Vec<(usize, NodeKey)>,
    /// Whether the code of a script the page inserted is on its way.
    coming: bool,
    /// The dedicated workers its scripts made, each on a thread of its own.
    workers: Pool,
    /// Its requests on their way.
    downloads: crate::resources::Downloads,
    /// Whether it may still be left for another as part of its load.
    may_leave: bool,
    /// Whether somebody lets it go on between calls, so that a call need not
    /// see to what the page has under way.
    looked_after: bool,
    /// Whether a script has written the document anew.
    rewritten: bool,
    /// Evaluations whose results were not asked for yet, and the number of
    /// the document each is of.
    begun: std::collections::HashMap<String, (u64, stint_webapi::evaluation::Evaluation)>,
    /// The frame that scripts, handles and nodes are of now.
    within: usize,
    /// Whether frames keep their documents for now, whatever scripts want.
    held: bool,
    /// The frames that have left a document whose requests go on.
    moved: Vec<usize>,
    /// Its frames among the pages of the session's service workers.
    services: Pages,
    /// The external stylesheets fetched for the page's text.
    sheets: Sheets,
    /// Whether a controller reads the page, which has its text made as it
    /// asks for it.
    live: bool,
}

/// A frame a page shows, but for the top-level one.
#[derive(Clone, Debug)]
pub struct FrameInfo {
    /// The number the frame keeps, whatever it shows. The page's own is
    /// zero.
    pub frame: u64,
    /// The frame that shows it, and the `iframe` in that one's document.
    pub over: u64,
    pub element: NodeKey,
    /// The number of its document: another for each it shows.
    pub document: u64,
    pub url: String,
    pub origin: String,
    pub name: String,
}

impl LivePage<'_> {
    /// The frames the page shows, each after the one that shows it.
    pub fn frames(&mut self) -> Vec<FrameInfo> {
        let mut shown = Vec::new();
        for frame in 1..self.page.frame_count() {
            if !self.page.is_shown(frame) {
                continue;
            }
            let Some((over, element)) = self.page.shown_by(frame) else {
                continue;
            };
            let name = self.page.world_in(over, |world| {
                world.with_document(|document| {
                    let name = document.attribute(element, "name");
                    name.unwrap_or_default().to_owned()
                })
            });
            let (born, document) = {
                let frame = self.page.frame(frame);
                (frame.born, frame.document)
            };
            let over = self.page.frame(over).born;
            let (url, origin) = self
                .page
                .world_in(frame, |world| (world.url.clone(), world.origin()));
            shown.push(FrameInfo {
                frame: born,
                over,
                element,
                document,
                url,
                origin,
                name,
            });
        }
        shown
    }
    /// Do something in the document of this number: scripts, handles and
    /// nodes are its own meanwhile. [`None`] when no frame shows it now.
    pub fn within<R>(&mut self, document: u64, act: impl FnOnce(&mut Self) -> R) -> Option<R> {
        let frame = self.page.showing(document)?;
        let before = std::mem::replace(&mut self.within, frame);
        let done = act(self);
        self.within = before;
        Some(done)
    }
    /// Show another document in a frame that shows this one now. An error
    /// says why none came.
    pub fn move_frame(&mut self, document: u64, request: Request) -> Result<(), String> {
        let frame = self.page.showing(document).filter(|frame| *frame > 0);
        let frame = frame.ok_or("No such frame")?;
        if self.stopped.is_some() {
            return Err("The page's scripts were stopped".into());
        }
        self.started = Instant::now();
        self.page.restart_watchdog(self.started);
        self.services.lease(self.started);
        self.page.frame_mut(frame).moves = 0;
        let moved = self.fetch_frame(frame, request);
        self.frames_changed = true;
        self.idle();
        moved
    }
    /// Have frames keep their documents, until their caller has said what a
    /// script came to that may have them left.
    pub fn hold_frames(&mut self, held: bool) {
        self.held = held;
    }
    /// What a script in the current frame comes to, without giving the page
    /// time to go on.
    pub fn peek(&mut self, source: &str) -> Option<stint_js::JsValue> {
        if self.stopped.is_some() {
            return None;
        }
        self.page.eval_in(self.within, source, "<peek>").ok()
    }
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
    /// Fetch what a picture of the page is made of, all at once and without
    /// cookies, for as long as `patience`. Each answer is where it came from
    /// in the end and what it holds, in the order asked. None of it is told
    /// to the page, so it may be another site's.
    pub fn picture_assets(
        &self,
        wanted: Vec<(String, Destination)>,
        patience: Duration,
    ) -> Vec<Option<(String, Vec<u8>)>> {
        const MOST: usize = 24 * 1024 * 1024;
        let mut found: Vec<_> = wanted.iter().map(|_| None).collect();
        let secure = self.url().starts_with("https:");
        let Ok(client) = self.client.anonymous() else {
            return found;
        };
        let client = std::sync::Arc::new(client);
        let few = std::sync::Arc::new(tokio::sync::Semaphore::new(16));
        self.io.block_on(async {
            let mut running = tokio::task::JoinSet::new();
            for (at, (url, kind)) in wanted.into_iter().enumerate() {
                let from = self.url().to_owned();
                let (client, few) = (client.clone(), few.clone());
                running.spawn(async move {
                    let _turn = few.acquire().await.ok()?;
                    let mut url = url::Url::parse(&url).ok()?;
                    // The client leaves following these to who asks, so that
                    // each place one leads to is looked at.
                    for _ in 0..6 {
                        let allowed =
                            url.scheme() == "https" || (url.scheme() == "http" && !secure);
                        if !allowed || !url.username().is_empty() || url.password().is_some() {
                            return None;
                        }
                        let mut request = Request::new(url.as_str(), kind).with_referrer(&from);
                        if kind == Destination::Image {
                            // Only what can be drawn.
                            let drawn =
                                "image/webp,image/png,image/svg+xml,image/jpeg,image/gif,*/*;q=0.5";
                            request = request.with_header("accept", drawn);
                        }
                        let answer = client.send(&request).await.ok()?;
                        if matches!(answer.status(), 301 | 302 | 303 | 307 | 308) {
                            url = url.join(answer.header("location")?).ok()?;
                            continue;
                        }
                        let wrong = match kind {
                            Destination::Style => answer.mime() != Some("text/css"),
                            _ => answer.mime() == Some("text/html"),
                        };
                        if !answer.is_ok() || wrong {
                            return None;
                        }
                        let data = answer.bytes(Some(MOST)).await.ok()?;
                        return Some((at, url.to_string(), data));
                    }
                    None
                });
            }
            let _ = tokio::time::timeout(patience, async {
                while let Some(done) = running.join_next().await {
                    if let Ok(Some((at, from, data))) = done {
                        found[at] = Some((from, data));
                    }
                }
            })
            .await;
        });
        found
    }
    pub fn resize(&mut self, size: (u32, u32)) {
        self.page.world_in(self.within, |w| w.viewport = size);
    }
    /// Have the page in another time zone, or the process's own. `false` if
    /// there is none of that name.
    pub fn set_timezone(&mut self, zone: Option<&str>) -> bool {
        self.page.set_timezone(zone)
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
    /// Whether a script has written the page anew, and it has loaded again,
    /// since this was last asked.
    pub fn rewritten(&mut self) -> bool {
        std::mem::take(&mut self.rewritten)
    }
    /// Say that [`LivePage::idle`] is called between other calls.
    pub fn look_after(&mut self) {
        self.looked_after = true;
    }
    /// What the page said on its console since this was last asked.
    pub fn console(&mut self) -> Vec<stint_webapi::ConsoleEntry> {
        self.page
            .said()
            .into_iter()
            .map(|(_, entry)| entry)
            .collect()
    }
    /// The same, each with the number of the document that said it.
    pub fn console_by_document(&mut self) -> Vec<(u64, stint_webapi::ConsoleEntry)> {
        self.page.said()
    }
    /// Give the page a moment: what is due of its timers, and what came of
    /// its requests. Whether it is still at work.
    pub fn idle(&mut self) -> bool {
        if self.stopped.is_some() {
            return false;
        }
        self.started = Instant::now();
        self.page.restart_watchdog(self.started);
        self.services.lease(self.started);
        self.run_timers(None, Duration::ZERO, Some(&mut |_: &mut Self| true));
        self.stopped.is_none()
            && (self.coming
                || self.downloads.active()
                || self.workers.active()
                || self.options.timers && self.outcome.pending_timers > 0)
    }
    /// What the page has requested so far, if the load is traced.
    pub fn api_calls(&self) -> &[crate::resources::ApiCall] {
        &self.outcome.api_calls
    }
    /// The page's text, with what its frames show where it shows them.
    pub fn text(&mut self) -> String {
        let (document, styles) = self.shown_document(true);
        stint_dom::to_visible_text(&document, &styles)
    }
    /// The elements of the page's document that its styles hide.
    pub fn hidden(&mut self) -> stint_dom::Hidden {
        let styles = self.styles(0, MAX_STYLE_WAIT);
        self.page
            .world(|w| w.with_document(|d| stint_dom::hidden_elements(d, &styles)))
    }
    /// Look at the page's document with every computed style, as its external
    /// stylesheets have it too. They are fetched for this, each once.
    pub fn styled<R>(&mut self, inspect: impl FnOnce(&crate::Cascade<'_>) -> R) -> R {
        self.styles(0, MAX_STYLE_WAIT);
        let scripted = self.page.scripted(0);
        let (sheets, client, io) = (&self.sheets, self.client, self.io);
        self.page.world(|world| {
            let site = crate::styles::Site {
                base: world.base(),
                viewport: world.viewport,
                client,
                io,
                left: Duration::ZERO,
            };
            world.with_document(|document| sheets.look(document, &scripted, &site, inspect))
        })
    }
    /// What the styles of a frame's document come to, as it stands. Its
    /// external stylesheets are fetched for this, each once.
    fn styles(&mut self, frame: usize, left: Duration) -> Styles {
        let which = self.options.stylesheets;
        if which == Stylesheets::Skip {
            return Styles::default();
        }
        let scripted = self.page.scripted(frame);
        // A frame is as its page sees it: how wide it is takes layout.
        let viewport = self.page.world(|world| world.viewport);
        let (sheets, client, io) = (&mut self.sheets, self.client, self.io);
        let mut said = Vec::new();
        let styles = self.page.world_in(frame, |world| {
            let site = crate::styles::Site {
                base: world.base(),
                viewport,
                client,
                io,
                left,
            };
            let fetch = which == Stylesheets::All;
            world.with_document(|d| sheets.read(d, &scripted, &site, fetch, &mut said))
        });
        for text in said {
            self.page.log_in(frame, Level::Error, text);
        }
        styles
    }
    /// The page's document as it stands, with what the frames show put
    /// where the page shows them, as the page hands it back when it is
    /// done, and what its styles come to when `styled`.
    fn shown_document(&mut self, styled: bool) -> (Document, Styles) {
        let styles_of = |page: &mut Self, frame| {
            if styled {
                page.styles(frame, MAX_STYLE_WAIT)
            } else {
                Styles::default()
            }
        };
        let mut styles = styles_of(self, 0);
        let (mut whole, keys) = self.page.world(|w| w.with_document(crate::frames::copy_of));
        styles = styles.moved(&keys);
        if !self.options.frames {
            return (whole, styles);
        }
        let mut shown = Vec::new();
        // Which node of each copy is which node of the original, the
        // top-level document's first: an `iframe` is a node of the frame
        // that shows the frame under it, as that frame's copy has it.
        let mut copies = vec![keys];
        for frame in 1..self.page.frame_count() {
            let url = self.page.world_in(frame, |w| w.url.clone());
            let own = styles_of(self, frame);
            let (document, keys) = self
                .page
                .world_in(frame, |w| w.with_document(crate::frames::copy_of));
            let shown_by = self.page.shown_by(frame).and_then(|(over, element)| {
                copies[over]
                    .get(&element)
                    .copied()
                    .map(|element| (over, element))
            });
            shown.push(crate::page::Shown {
                gone: false,
                url,
                shown_by,
                document,
                styles: own.moved(&keys),
            });
            copies.push(keys);
        }
        crate::frames::inline(&mut whole, &mut styles, &mut shown);
        (whole, styles)
    }
    /// Inspect a consistent DOM on its isolate thread.
    pub fn with_document<R>(&mut self, inspect: impl FnOnce(&Document) -> R) -> R {
        self.page
            .world_in(self.within, |world| world.with_document(inspect))
    }
    pub fn describe(&mut self, id: &str) -> Option<(stint_dom::NodeKey, u8, String)> {
        self.page.describe(self.within, id)
    }
    pub fn resolve(&mut self, key: stint_dom::NodeKey, id: &str) -> Option<()> {
        self.page.resolve(self.within, key, id)
    }
    pub fn release(&mut self, id: &str) {
        self.page.world_in(self.within, |w| {
            w.handles.remove(id);
        });
    }
    /// The page's document as HTML, with what its frames show where it
    /// shows them.
    pub fn html(&mut self) -> String {
        stint_dom::to_html(&self.shown_document(false).0, None)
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
        self.services.lease(self.started);
        let before = self.version();
        let result = self
            .page
            .begin_evaluation(self.within, source, arguments, wait);
        self.frames_changed |= self.version() != before;
        if matches!(&result,Err(e) if e.terminated) {
            self.stopped = Some(Stop::Terminated);
        }
        let result = result?;
        let (frame, document) = (self.within, self.page.frame(self.within).document);
        if self.looked_after {
            let mut done = |page: &mut Self| !wait || !page.page.pending(&result);
            self.run_timers(wait.then_some(&result), Duration::ZERO, Some(&mut done));
        } else {
            self.run_timers(wait.then_some(&result), Duration::ZERO, None);
        }
        if self.stopped.is_some() {
            return Err(JsError::terminated());
        }
        if self.page.frame(frame).document != document {
            return Err(JsError::message("Execution context was destroyed"));
        }
        self.page
            .finish_evaluation(frame, result, wait, by_value, retain)
    }
    /// Run a script, or apply a function to retained handles, and keep what
    /// comes of it under `key` until [`LivePage::end`] asks for it. Meanwhile
    /// the page goes on as [`LivePage::idle`] has it, so that a promise may
    /// wait for what its caller does next.
    pub fn begin(
        &mut self,
        key: &str,
        source: &str,
        arguments: Option<&[String]>,
        wait: bool,
    ) -> Result<(), JsError> {
        if self.stopped.is_some() {
            return Err(JsError::terminated());
        }
        self.started = Instant::now();
        self.page.restart_watchdog(self.started);
        self.services.lease(self.started);
        let before = self.version();
        let result = self
            .page
            .begin_evaluation(self.within, source, arguments, wait);
        self.frames_changed |= self.version() != before;
        if matches!(&result, Err(e) if e.terminated) {
            self.stopped = Some(Stop::Terminated);
        }
        let document = self.page.frame(self.within).document;
        self.begun.insert(key.to_owned(), (document, result?));
        self.idle();
        Ok(())
    }
    /// A number that changes when the current document does.
    fn version(&mut self) -> u64 {
        self.page
            .world_in(self.within, |world| world.with_document(Document::version))
    }
    /// Whether what [`LivePage::begin`] was given has its result, or never
    /// will.
    pub fn settled(&mut self, key: &str) -> bool {
        let begun = self.begun.get(key);
        self.stopped.is_some()
            || begun.is_none_or(|(document, begun)| {
                self.page.showing(*document).is_none() || !self.page.pending(begun)
            })
    }
    /// The result of what [`LivePage::begin`] was given.
    pub fn end(
        &mut self,
        key: &str,
        wait: bool,
        by_value: bool,
        retain: Option<&str>,
    ) -> Result<stint_js::JsValue, JsError> {
        let begun = self.begun.remove(key);
        let (document, begun) = begun.ok_or_else(|| JsError::message("No such evaluation"))?;
        if self.stopped.is_some() {
            return Err(JsError::terminated());
        }
        let frame = self.page.showing(document);
        let frame = frame.ok_or_else(|| JsError::message("Execution context was destroyed"))?;
        self.page
            .finish_evaluation(frame, begun, wait, by_value, retain)
    }
    /// Keep running the page's timers and requests for up to `time`, or until
    /// it has none left.
    pub fn wait(&mut self, time: Duration) {
        if self.stopped.is_some() {
            return;
        }
        self.started = Instant::now();
        self.page.restart_watchdog(self.started);
        self.services.lease(self.started);
        self.run_timers(None, time, None);
    }
    fn scripts(&mut self, frame: usize) -> Scripts<'_> {
        Scripts::new(&mut self.page, self.client, self.io, frame)
    }

    /// Run scripts in a frame until there are none ready, unless the load
    /// runs none or they were stopped.
    fn run(&mut self, frame: usize, run: impl FnOnce(&mut Scripts<'_>) -> Result<(), Stop>) {
        let before = self.page.scripts;
        if self.options.scripts
            && self.stopped.is_none()
            && let Err(stop) = run(&mut self.scripts(frame))
        {
            self.stopped = Some(stop);
        }
        // What ran may have shown a frame, or posted to one.
        self.frames_changed |= self.page.scripts != before;
    }

    /// Run in every frame what scripts inserted or deferred.
    fn run_queued(&mut self) {
        for frame in 0..self.page.frame_count() {
            self.run(frame, |scripts| scripts.queued(true));
        }
    }

    /// The same for a page that has loaded, which goes on while the code of
    /// such a script is on its way.
    fn run_ready(&mut self) {
        let mut coming = false;
        for frame in 0..self.page.frame_count() {
            if self
                .page
                .world_in(frame, |world| world.has_queued_scripts())
            {
                self.run(frame, |scripts| {
                    coming |= scripts.ready()?;
                    Ok(())
                });
            }
        }
        self.coming = coming;
    }

    /// Whether the page is about to be left for another. One that has loaded
    /// is left when its caller sees to it.
    fn leaves(&mut self) -> bool {
        self.may_leave && self.page.world(|world| world.is_leaving())
    }

    /// Whether a script wants another page in place of this one.
    pub fn is_leaving(&mut self) -> bool {
        self.page.world(|world| world.is_leaving())
    }

    /// Where a script wants to leave the page for, which is answered once.
    pub fn take_leaving(&mut self) -> Option<stint_webapi::Leaving> {
        self.page.world(World::take_leaving)
    }

    /// Leave the page if its `refresh` says so, now or after a moment. One
    /// that only shows the page again is for somebody who watches it.
    fn refresh(&mut self) {
        let longest = self.options.settle.max(Duration::from_secs(1));
        let to = self.page.world(|world| {
            let text = world.with_document(|document| {
                document.document_element().and_then(|root| {
                    let metas = document.elements_by_tag_name(root, "meta");
                    metas.into_iter().find_map(|meta| {
                        document
                            .attribute(meta, "http-equiv")
                            .filter(|name| name.trim().eq_ignore_ascii_case("refresh"))?;
                        document.attribute(meta, "content").map(str::to_owned)
                    })
                })
            })?;
            let (after, to) = refresh_of(&text)?;
            let to = url::Url::parse(world.base()).ok()?.join(to).ok()?;
            let to = to.to_string();
            let page = |url: &str| url.split('#').next().map(str::to_owned);
            (after <= longest && page(&to) != page(&world.url)).then_some(to)
        });
        if let Some(to) = to {
            self.page.world(|world| {
                if !world.is_leaving() {
                    world.leave_for(&to);
                }
            });
        }
    }

    /// Note that V8 stopped a listener, when it did.
    fn note<T>(&mut self, fired: Result<T, JsError>) {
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

    /// The same, said on the console of a frame: the page's own load is
    /// whole when a frame's document is not.
    fn cut_short_in(&mut self, frame: usize, error: String) {
        if frame == 0 {
            self.cut_short(error);
        } else {
            self.page.log_in(
                frame,
                Level::Error,
                format!("The document was cut short: {error}"),
            );
        }
    }

    /// Read the rest of a document until it has all arrived or the budget
    /// ran out, doing with it as `way` says, into the frame `frame`.
    /// `first` is bytes already read, and `read` brings more.
    fn read_document(
        &mut self,
        frame: usize,
        way: Way,
        first: Option<Read>,
        mut read: impl FnMut(&mut Self) -> Read,
    ) {
        let max_bytes = self.options.budget.max_bytes;
        let mut pending = Vec::new();
        let mut scan = crate::ahead::Scan::new(&self.page.url_in(frame));
        let mut probe = Vec::new();
        let mut first = first;
        let mut eof = false;
        loop {
            if self.started.elapsed() >= self.options.budget.timeout {
                if frame > 0 || self.outcome.error.is_none() {
                    self.cut_short_in(frame, "timed out while parsing the document".into());
                }
                return;
            }
            if matches!(way, Way::Parse) {
                // Parser scripts run where they are, and hold the parser up.
                self.run(frame, |scripts| {
                    scripts.parser().and_then(|()| scripts.queued(false))
                });
                if self.leaves() {
                    return;
                }
                // A worker one of them made starts now, and works while
                // the rest of the document arrives.
                self.start_workers();
                if eof && pending.is_empty() {
                    return;
                }
            }
            if !eof {
                match first.take().unwrap_or_else(|| read(self)) {
                    Read::Data(bytes) => {
                        let fits = (max_bytes - self.outcome.bytes).min(bytes.len());
                        if let Some(body) = &mut self.response_body
                            && frame == 0
                        {
                            body.extend_from_slice(&bytes[..fits]);
                        }
                        // Inspect only the main HTML response. Retain enough overlap
                        // to recognize a prompt split across network reads.
                        if frame == 0
                            && matches!(way, Way::Parse)
                            && !self.outcome.challenge
                            && let Some(status @ (403 | 429)) = self.outcome.status
                            && probe.len() < 65536
                        {
                            let overlap = MARKERS.iter().map(|m| m.len() - 1).max().unwrap_or(0);
                            let start = probe.len().saturating_sub(overlap);
                            probe.extend_from_slice(&bytes[..fits.min(65536 - probe.len())]);
                            self.outcome.challenge = is_bot_check_page(status, &probe[start..]);
                        }
                        pending.extend_from_slice(&bytes[..fits]);
                        if matches!(way, Way::Parse) && self.options.scripts {
                            let named = scan.read(&bytes[..fits]);
                            self.scripts(frame).ask(named);
                        }
                        self.outcome.bytes += fits;
                        if fits < bytes.len() {
                            self.cut_short_in(
                                frame,
                                format!("more than the {max_bytes} bytes one page may read"),
                            );
                            eof = true;
                        }
                    }
                    Read::End => eof = true,
                    Read::Failed(error) => {
                        self.cut_short_in(frame, error);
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
                        self.page.world_in(frame, |world| world.feed(&chunk));
                        // An `iframe` the parser makes here shows a frame
                        // from now on, for the scripts after it to reach.
                        if self.options.frames {
                            self.frames_changed |=
                                chunk.windows(7).any(|w| w.eq_ignore_ascii_case(b"<iframe"));
                            self.attach_frames();
                        }
                    }
                    // What scripts inserted runs once the parser has moved
                    // past where it was inserted, as a browser's does.
                    self.run(frame, |scripts| scripts.queued(true));
                }
                Way::Show => {
                    if eof {
                        let html = plain_document(&decode(&pending));
                        self.page
                            .world_in(frame, |world| world.feed(html.as_bytes()));
                        return;
                    }
                }
            }
        }
    }

    // ---- Frames: what the `iframe` elements show ----

    /// Run the scripts of documents that scripts write anew, and finish
    /// those that are whole as any other.
    fn look_after_written(&mut self) {
        for frame in 0..self.page.frame_count() {
            if self.stopped.is_some() || !self.page.world_in(frame, |world| world.is_rewriting()) {
                continue;
            }
            self.run(frame, |scripts| {
                scripts.parser().and_then(|()| scripts.queued(true))
            });
            if self.page.world_in(frame, World::take_rewritten) {
                self.shown(frame);
                self.frames_changed = true;
                self.rewritten |= frame == 0;
            }
        }
    }

    /// Look after the frames: note those the documents have come to show
    /// since the last look, then show what the frames ask for. Nothing
    /// when the page shows no frames, or once scripts were stopped. Whether
    /// any went to another document of itself.
    fn look_after_frames(&mut self) -> bool {
        if !self.options.frames || self.stopped.is_some() {
            return false;
        }
        let moved = self.move_frames();
        self.attach_frames();
        self.show_frames(None);
        moved
    }

    /// The `iframe` elements of a frame's document that show no frame.
    fn unshown(&mut self, frame: usize) -> Vec<NodeKey> {
        self.page.world_in(frame, |world| {
            let shown: Vec<NodeKey> = world
                .frames
                .children
                .iter()
                .map(|child| child.element)
                .collect();
            world.with_document(|document| {
                document
                    .elements_by_tag_name(document.document_node(), "iframe")
                    .into_iter()
                    .filter(|element| {
                        !shown.contains(element) && !world.frames.was_refused(*element)
                    })
                    .collect()
            })
        })
    }

    /// Note each `iframe` a document has come to show without a frame, so
    /// that it shows one: an empty document, of the origin of the frame
    /// that shows it, which that frame reaches as a browser's does.
    fn attach_frames(&mut self) {
        if !self.frames_changed || !self.options.frames || self.stopped.is_some() {
            return;
        }
        self.frames_changed = false;
        self.end_frames();
        let count = self.page.frame_count();
        // An `iframe` that was given something else to show.
        for frame in 1..count {
            if !self.page.frame(frame).to_load
                && !self.page.frame(frame).gone
                && self.attributes(frame) != self.page.frame(frame).asked
            {
                self.page.frame_mut(frame).to_load = true;
            }
        }
        for shown_by in 0..count {
            for element in self.unshown(shown_by) {
                let too_many = self.page.live_frames() > MAX_FRAMES;
                let too_deep = self.page.depth(shown_by) >= MAX_DEPTH;
                if too_many || too_deep {
                    let why = if too_many {
                        format!("Stopped: a page may show at most {MAX_FRAMES} frames")
                    } else {
                        format!("Stopped: a page may nest frames at most {MAX_DEPTH} deep")
                    };
                    self.page
                        .world_in(shown_by, |world| world.frames.refuse(element));
                    self.page.log_in(shown_by, Level::Error, why);
                    self.late_loads.push((shown_by, element));
                    continue;
                }
                match self.page.add_frame(shown_by, element, true) {
                    Ok(frame) => {
                        self.page.frame_mut(frame).asked = self.attributes(frame);
                        self.equip(frame);
                    }
                    Err(error) => {
                        self.page.log_in(shown_by, Level::Error, error.to_string());
                        self.loaded_at(shown_by, element);
                    }
                }
            }
        }
    }

    /// Show what the frames that were attached ask for, in the order they
    /// were attached: those the frame `shown_by` shows, or every frame's
    /// when `None`. A frame shows its own frames before it says it has
    /// loaded, and no others, so that frames beside one another load in
    /// the order they come.
    fn show_frames(&mut self, shown_by: Option<usize>) {
        while self.stopped.is_none()
            && self.started.elapsed() < self.options.budget.timeout
            && let Some(frame) = self.page.next_to_load(shown_by)
        {
            if shown_by.is_none() {
                for (shown_by, element) in std::mem::take(&mut self.late_loads) {
                    self.loaded_at(shown_by, element);
                }
            }
            self.page.clear_to_load(frame);
            match self.asked(frame) {
                Some(ToLoad::Written { html }) => {
                    if let Err(error) = self.move_to(frame, "about:srcdoc") {
                        return self.frame_failed(frame, &error);
                    }
                    self.start_scripts(frame);
                    self.read_document(
                        frame,
                        Way::Parse,
                        Some(Read::Data(Bytes::from(html))),
                        |_| Read::End,
                    );
                    self.shown(frame);
                }
                Some(ToLoad::At { url, referrer }) => {
                    let request = Request::new(&*url, Destination::Iframe).with_referrer(referrer);
                    let _ = self.fetch_frame(frame, request);
                }
                // Nothing to show: the frame says it has loaded all the
                // same, as a browser's does for an empty `iframe`.
                None => {
                    if self.page.url_in(frame) != "about:blank"
                        && let Err(error) = self.move_to(frame, "about:blank")
                    {
                        return self.frame_failed(frame, &error);
                    }
                    self.start_scripts(frame);
                    self.loaded(frame);
                }
            }
        }
    }

    /// What the `iframe` showing the frame says of what to show: its
    /// `srcdoc` and its `src`.
    fn attributes(&mut self, frame: usize) -> (Option<String>, Option<String>) {
        let Some((shown_by, element)) = self.page.shown_by(frame) else {
            return (None, None);
        };
        self.page.world_in(shown_by, |world| {
            world.with_document(|document| {
                (
                    document.attribute(element, "srcdoc").map(str::to_owned),
                    document.attribute(element, "src").map(str::to_owned),
                )
            })
        })
    }

    /// Have the frame show another document, which is still to come. What
    /// its last one had under way is over.
    fn move_to(&mut self, frame: usize, url: &str) -> Result<(), String> {
        self.page
            .move_frame_to(frame, url)
            .map_err(|error| error.to_string())?;
        for worker in self.page.leave_workers(frame) {
            self.workers.end(worker);
        }
        self.moved.push(frame);
        self.equip(frame);
        // The frames it showed itself are gone with it.
        self.frames_changed = true;
        Ok(())
    }

    /// Give a frame's document what the page's own was given.
    fn equip(&mut self, frame: usize) {
        equip(
            &mut self.page,
            &self.services,
            frame,
            self.options,
            self.client,
            self.io,
            self.started,
        );
        let storage = self.page.world(|world| world.storage.clone());
        let name = self.page.shown_by(frame).and_then(|(over, element)| {
            self.page.world_in(over, |world| {
                world.with_document(|d| d.attribute(element, "name").map(str::to_owned))
            })
        });
        self.page.world_in(frame, |world| {
            world.storage = storage;
            if let Some(name) = name {
                world.window_name = name;
            }
        });
    }

    /// Run in a frame's document what is to come before its own scripts, in
    /// a window of the size its `iframe` has.
    fn start_scripts(&mut self, frame: usize) {
        if !self.options.init_frames {
            return;
        }
        let place = self.place_of(frame);
        if let Some((size, _)) = &place {
            self.page.world_in(frame, |world| world.viewport = *size);
        }
        start_scripts(&mut self.page, frame, self.options);
        if let Some((_, seen)) = place {
            self.show_part(frame, &seen);
        }
    }

    /// Tell a frame which part of its window is in view.
    fn show_part(&mut self, frame: usize, seen: &str) {
        let source = format!(
            "if(String(globalThis.__stintSeen)!=='{seen}'){{Object.defineProperty(globalThis,'__stintSeen',{{value:[{seen}],configurable:true}});dispatchEvent(new Event('__stintseen'))}}"
        );
        let shown = self.page.eval_in(frame, &source, "<seen>");
        self.note(shown);
    }

    /// The size of the `iframe` that shows a frame, and the part of it in
    /// view: its left, top, right and bottom.
    fn place_of(&mut self, frame: usize) -> Option<((u32, u32), String)> {
        const HANDLE: &str = "stint:size";
        let (over, element) = self.page.shown_by(frame)?;
        self.page.resolve(over, element, HANDLE)?;
        let source = "(el=>{const r=el.getBoundingClientRect(),s=globalThis.__stintSeen??[0,0,innerWidth,innerHeight];
            return [el.clientWidth,el.clientHeight,Math.max(s[0]-r.left,0),Math.max(s[1]-r.top,0),
                Math.min(s[2]-r.left,r.width),Math.min(s[3]-r.top,r.height)].join()})";
        let asked = self
            .page
            .begin_evaluation(over, source, Some(&[HANDLE.to_owned()]), false)
            .and_then(|size| self.page.finish_evaluation(over, size, false, false, None));
        self.page.world_in(over, |world| {
            world.handles.remove(HANDLE);
        });
        let Ok(stint_js::JsValue::String(place)) = asked else {
            return None;
        };
        let mut parts = place.splitn(3, ',');
        let size = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
        Some((size, parts.next()?.to_owned()))
    }

    /// Tell a frame how large the `iframe` that shows it is now, and what
    /// part of it is in view.
    pub fn fit_frame(&mut self, document: u64) {
        let Some(frame) = self.page.showing(document).filter(|frame| *frame > 0) else {
            return;
        };
        let Some((size, seen)) = self.place_of(frame) else {
            return;
        };
        if self.page.world_in(frame, |world| world.viewport) != size {
            self.page.world_in(frame, |world| world.viewport = size);
            let fired = self.page.fire_in(frame, Target::Window, "resize", false);
            self.note(fired);
        }
        self.show_part(frame, &seen);
    }

    /// Let those frames go whose `iframe` is no longer on the page.
    fn end_frames(&mut self) {
        for frame in 1..self.page.frame_count() {
            if self.page.frame(frame).gone || self.page.is_shown(frame) {
                continue;
            }
            for worker in self.page.leave_workers(frame) {
                self.workers.end(worker);
            }
            self.moved.push(frame);
            self.services.end(frame);
            if let Err(error) = self.page.end_frame(frame) {
                self.page.log(Level::Error, error.to_string());
            }
        }
    }

    /// Go where the frames' own scripts want to. Whether any did.
    fn move_frames(&mut self) -> bool {
        let mut moved = false;
        if self.held {
            return moved;
        }
        for frame in 1..self.page.frame_count() {
            // What a caller's script came to is read before it goes with
            // the document.
            let document = self.page.frame(frame).document;
            let kept = frame == self.within
                || self
                    .begun
                    .values()
                    .any(|(of, begun)| *of == document && !self.page.pending(begun));
            if kept {
                continue;
            }
            let Some(to) = self.page.world_in(frame, World::take_leaving) else {
                continue;
            };
            if self.stopped.is_some() || !self.page.is_shown(frame) {
                continue;
            }
            let state = self.page.frame_mut(frame);
            state.moves += 1;
            if state.moves > MAX_MOVES {
                if state.moves == MAX_MOVES + 1 {
                    let why = format!(
                        "Not followed: the frame was left for another document {MAX_MOVES} times"
                    );
                    self.page.log_in(frame, Level::Error, why);
                }
                continue;
            }
            let from = self.page.url_in(frame);
            let request = request_for(to, &from, Destination::Iframe);
            let _ = self.fetch_frame(frame, request);
            moved = true;
        }
        moved
    }

    /// What the `iframe` showing the frame asks for now: its `srcdoc`, or
    /// the document its `src` names, resolved as the showing frame would;
    /// nothing for an address that is not shown in a frame here.
    fn asked(&mut self, frame: usize) -> Option<ToLoad> {
        let (shown_by, _) = self.page.shown_by(frame)?;
        let (srcdoc, src) = self.attributes(frame);
        self.page.frame_mut(frame).asked = (srcdoc.clone(), src.clone());
        let (base, referrer) = self.page.world_in(shown_by, |world| {
            (world.base().to_owned(), world.url.clone())
        });
        if let Some(html) = srcdoc.filter(|html| !html.is_empty()) {
            return Some(ToLoad::Written { html });
        }
        let src = src.map(|src| src.trim().to_owned())?;
        if src.is_empty() || src == "about:blank" {
            return None;
        }
        let url = url::Url::parse(&base).ok()?.join(&src).ok()?.to_string();
        (url.starts_with("http://") || url.starts_with("https://"))
            .then_some(ToLoad::At { url, referrer })
    }

    /// Show in the frame the document asked for. An error says why it does
    /// not, as the console does.
    fn fetch_frame(&mut self, frame: usize, request: Request) -> Result<(), String> {
        if self.page.next_document() > MAX_DOCUMENTS {
            let why =
                format!("Stopped: a page's frames may show at most {MAX_DOCUMENTS} documents");
            self.frame_failed(frame, &why);
            return Err(why);
        }
        let over = self.page.shown_by(frame).map_or(0, |(over, _)| over);
        let request = request.for_frame(stint_net::Shower {
            frame: self.page.frame(frame).born,
            over: self.page.frame(over).born,
            document: self.page.next_document(),
        });
        let remaining = self.options.budget.remaining(self.started.elapsed());
        let response = self
            .io
            .block_on(async { tokio::time::timeout(remaining, self.client.send(&request)).await });
        let mut response = match response {
            Err(_) => {
                let why = "timed out waiting for the document";
                self.frame_failed(frame, why);
                return Err(why.into());
            }
            Ok(Err(error)) => {
                self.frame_failed(frame, &error.to_string());
                return Err(error.to_string());
            }
            Ok(Ok(response)) => response,
        };
        // Whether the document may be shown under these frames, as it
        // says itself.
        let ancestors = self.ancestors(frame);
        if let Some(why) = crate::framing::refused(response.headers(), response.url(), &ancestors) {
            let shown_by = self.page.shown_by(frame).map_or(0, |(over, _)| over);
            self.page.log_in(shown_by, Level::Error, &*why);
            self.loaded(frame);
            return Err(why);
        }
        // The frame showing it asked for the document, so its console
        // says what came of that.
        if response.status() >= 400 {
            let status = response.status();
            self.page.log_in(
                self.page.shown_by(frame).map_or(0, |(over, _)| over),
                Level::Error,
                format!("Failed to load resource: the server responded with a status of {status}"),
            );
        }
        if let Err(error) = self.move_to(frame, response.url()) {
            self.frame_failed(frame, &error);
            return Err(error);
        }
        enter(
            &mut self.page,
            &mut self.services,
            frame,
            self.options,
            self.client,
            self.io,
            self.started,
        );
        if let Some(referer) = request.referer() {
            self.page.world_in(frame, |world| world.referrer = referer);
        }
        self.start_scripts(frame);
        let (way, first) = match is_html(response.mime()) {
            Some(html) => (if html { Way::Parse } else { Way::Show }, None),
            None => match self.read(&mut response) {
                Read::Data(bytes) => (
                    if sniffs_html(&bytes) {
                        Way::Parse
                    } else {
                        Way::Show
                    },
                    Some(bytes),
                ),
                Read::End => (Way::Show, None),
                Read::Failed(error) => {
                    self.cut_short_in(frame, error);
                    (Way::Show, None)
                }
            },
        };
        self.read_document(frame, way, first.map(Read::Data), |page| {
            page.read(&mut response)
        });
        self.shown(frame);
        Ok(())
    }

    /// The origins of the frames over a frame, the one showing it first.
    fn ancestors(&mut self, frame: usize) -> Vec<String> {
        let mut ancestors = Vec::new();
        let mut over = self.page.shown_by(frame);
        while let Some((shown_by, _)) = over {
            ancestors.push(self.page.world_in(shown_by, |world| world.origin()));
            over = self.page.shown_by(shown_by);
        }
        ancestors
    }

    /// A frame's document did not come: the console of the frame that
    /// asked for it says why, and its `iframe` has loaded all the same.
    fn frame_failed(&mut self, frame: usize, error: &str) {
        let shown_by = self.page.shown_by(frame).map_or(0, |(over, _)| over);
        self.page.log_in(
            shown_by,
            Level::Error,
            format!("Failed to load resource: {error}"),
        );
        self.loaded(frame);
    }

    /// A frame's document has arrived: finish it as the top-level one is,
    /// show the frames it shows, and say it has loaded, at its window and
    /// then at its `iframe`.
    fn shown(&mut self, frame: usize) {
        self.page.world_in(frame, |world| {
            world.finish_parsing();
            world.set_ready_state(ReadyState::Interactive);
        });
        if self.options.scripts {
            self.run(frame, |scripts| {
                scripts.parser().and_then(|()| scripts.queued(true))
            });
        }
        // The frames it shows load before it says it has.
        if self.options.frames {
            self.attach_frames();
            self.show_frames(Some(frame));
        }
        if self.stopped.is_none() && self.started.elapsed() < self.options.budget.timeout {
            let document = Target::Node(self.page.world_in(frame, |world| world.document_node()));
            let fired = self.page.fire_in(frame, document, "DOMContentLoaded", true);
            self.note(fired);
            self.page
                .world_in(frame, |world| world.set_ready_state(ReadyState::Complete));
            if self.stopped.is_none() {
                let fired = self.page.fire_in(frame, Target::Window, "load", false);
                self.note(fired);
            }
        }
        self.page
            .world_in(frame, |world| world.set_ready_state(ReadyState::Complete));
        self.loaded(frame);
    }

    /// Say that the `iframe` showing the frame has loaded, as a browser
    /// does whether or not the frame's document did.
    fn loaded(&mut self, frame: usize) {
        if let Some((shown_by, element)) = self.page.shown_by(frame) {
            self.loaded_at(shown_by, element);
        }
    }

    /// Fire `load` at an `iframe` in a frame's document, if it is still
    /// there. What hears it may show a frame or post to one.
    fn loaded_at(&mut self, shown_by: usize, element: NodeKey) {
        let there = self.page.world_in(shown_by, |world| {
            world.with_document(|document| document.contains(element))
        });
        if !there {
            return;
        }
        let fired = self
            .page
            .fire_in(shown_by, Target::Node(element), "load", false);
        self.note(fired);
        self.frames_changed = true;
    }

    /// Parse what is left, run what waited for the document, fire the load
    /// events, run what timers fall due, and hand everything back.
    fn finish(mut self, controller: &mut Option<impl FnOnce(&mut LivePage<'_>)>) -> Ending {
        if self.leaves() {
            return self.left();
        }
        self.page.world(|world| {
            world.finish_parsing();
            world.set_ready_state(ReadyState::Interactive);
        });
        if self.options.scripts {
            self.run(0, |scripts| {
                scripts.parser().and_then(|()| scripts.queued(true))
            });
        }
        self.refresh();
        if self.leaves() {
            return self.left();
        }
        // What the document's `iframe`s show loads before the page says it
        // has.
        self.look_after_frames();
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
        if let Some(condition) = &self.options.wait_for {
            self.outcome.unmet = self.wait_for(condition).err();
            // What it waited for is there: the rest need not come.
            self.downloads = Default::default();
        }
        let settled = Instant::now() + self.options.settle;
        self.run_timers(None, self.options.settle, None);
        if self.leaves() {
            return self.left();
        }
        if !self.may_leave && self.take_leaving().is_some() {
            self.page.log(
                Level::Error,
                format!("Not followed: the page was the last of {MAX_MOVES} in a row to be left for another"),
            );
        }
        self.may_leave = false;
        let budget = self.options.budget.timeout;
        let pending = self.outcome.pending_timers;
        if self.stopped.is_none()
            && self.outcome.error.is_none()
            && self.options.timers
            && pending > 0
            && self.started.elapsed() >= budget
            && Instant::now() < settled
        {
            // The page was still at work, and would have been given longer.
            let why = format!(
                "The load ran out of its {} ms before it had settled for {} ms: {pending} timer{} still pending",
                budget.as_millis(),
                self.options.settle.as_millis(),
                if pending == 1 { "" } else { "s" },
            );
            self.page.log(Level::Error, why.clone());
            self.outcome.error = Some(why);
        }

        self.outcome.state = match (self.stopped, self.outcome.error.is_some()) {
            (Some(_), _) => LoadState::ScriptLimit,
            (None, true) => LoadState::Truncated,
            (None, false) => LoadState::Loaded,
        };
        self.outcome.scripts = self.page.scripts;
        if let Some(controller) = controller.take() {
            controller(&mut self);
        }
        // Nobody is left to ask a live page for its text.
        let mut styles = Vec::new();
        if !self.live && self.options.stylesheets != Stylesheets::Skip {
            let frames = if self.options.frames {
                self.page.frame_count()
            } else {
                1
            };
            for frame in 0..frames {
                let left = self.options.budget.remaining(self.started.elapsed());
                styles.push(self.styles(frame, left));
            }
        }
        let (document, console, mut shown) = self.page.into_all();
        self.outcome.frames = shown
            .iter()
            .filter(|frame| !frame.gone)
            .map(|frame| frame.url.clone())
            .collect();
        self.outcome.document = document;
        let mut styles = styles.into_iter();
        self.outcome.styles = styles.next().unwrap_or_default();
        for (frame, styles) in shown.iter_mut().zip(styles) {
            frame.styles = styles;
        }
        if self.options.frames {
            // What the frames show goes where the page shows them.
            let LoadOutcome {
                document, styles, ..
            } = &mut self.outcome;
            crate::frames::inline(document, styles, &mut shown);
        }
        self.outcome.script_errors = console
            .iter()
            .filter(|entry| entry.level == Level::Uncaught)
            .count();
        self.outcome.console = console;
        if !self.live
            && self.outcome.state == LoadState::Loaded
            && let Some(why) = self.outcome.wiped(|document| {
                let sent = self.response_body.as_deref()?;
                let sent = stint_dom::parse_html(sent).document;
                let mut styles = Styles::default();
                if self.options.stylesheets != Stylesheets::Skip {
                    let site = crate::styles::Site {
                        base: document,
                        viewport: self.options.viewport.unwrap_or(DEFAULT_VIEWPORT),
                        client: self.client,
                        io: self.io,
                        left: Duration::ZERO,
                    };
                    let scripted = Scripted::default();
                    styles = self
                        .sheets
                        .read(&sent, &scripted, &site, false, &mut Vec::new());
                }
                Some(stint_dom::to_visible_text(&sent, &styles))
            })
        {
            self.outcome.state = LoadState::ScriptError;
            self.outcome.error = Some(why);
        }
        tracing::debug!(
            url = %self.outcome.url,
            state = ?self.outcome.state,
            scripts = self.outcome.scripts,
            frames = self.outcome.frames.len(),
            "loaded"
        );
        self.outcome.into()
    }

    /// Give the page up for the one it is left for.
    fn left(mut self) -> Ending {
        match self.take_leaving() {
            Some(to) => {
                tracing::debug!(from = %self.outcome.url, to = to.url, "left");
                let from = self.page.world(|world| world.url.clone());
                Ending::Left(from, to)
            }
            None => self.outcome.into(),
        }
    }

    /// Run the page until `condition` is true. An error says why that will
    /// not be.
    fn wait_for(&mut self, condition: &str) -> Result<(), String> {
        let condition = serde_json::to_string(condition).expect("text serializes");
        let source = format!("!!(0,eval)({condition})");
        let mut threw = None;
        let mut met = false;
        let mut bad = false;
        let mut check = |loading: &mut Self| {
            threw = None;
            match loading.page.eval(&source, "<wait>") {
                Ok(value) => met = value == stint_js::JsValue::Bool(true),
                // What is not there yet may still come.
                Err(error) => {
                    let said = error.describe();
                    bad = error.terminated || said.starts_with("SyntaxError");
                    threw = Some(said);
                }
            }
            met || bad
        };
        let budget = self.options.budget;
        if !check(self) {
            let left = budget.remaining(self.started.elapsed());
            self.run_timers(None, left, Some(&mut check));
            // The page may have just done its last.
            let _ = self.stopped.is_some() || check(self);
        }
        self.settle();
        if met {
            return Ok(());
        }
        if bad {
            return Err(threw.unwrap_or_default());
        }
        let why = if self.stopped.is_some() {
            "the page's scripts were stopped first"
        } else if self.started.elapsed() >= budget.timeout {
            "the load ran out of time first"
        } else {
            "the page has nothing left to do"
        };
        Err(match threw {
            Some(error) => format!("{why} ({error})"),
            None => why.to_owned(),
        })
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

    /// Start the workers scripts asked for since last asked, and then pass
    /// on what was posted to them, and which were ended: in that order, as a
    /// message posted by the script that made the worker is for it. A
    /// worker's thread fetches its own script, so the page's thread is not
    /// held up by it; only what the page holds, under a blob URL, is read
    /// here, where the store is.
    fn start_workers(&mut self) {
        let (mut starts, posted, ended) = self.page.take_workers();
        // A page that was stopped starts nothing more.
        if self.stopped.is_some() || self.page.out_of_memory() {
            starts.clear();
        }
        for Asked { id, frame, start } in starts {
            let origin = self.page.world_in(frame, |world| world.origin());
            let address = url::Url::parse(&start.url).ok();
            let cross = address
                .as_ref()
                .is_some_and(|url| url.origin().ascii_serialization() != origin);
            // A module worker's script is same-origin, as the HTML
            // standard has it.
            let module = start.module && !cross;
            let held = address
                .as_ref()
                .is_some_and(|url| url.scheme() == "blob")
                .then(|| self.scripts(frame).fetch(&start.url, start.module).ok())
                .flatten();
            let allowed = address.as_ref().is_some_and(|url| match url.scheme() {
                "http" | "https" => !start.module || module,
                "blob" => held.is_some(),
                _ => false,
            });
            if !allowed {
                let failed = self.page.worker_event(id, WorkerEvent::Failed);
                self.note(failed);
                continue;
            }
            let mut options = self.page.said_of(frame);
            // The frame that made the worker is where it came from.
            options.referrer = self.page.url_in(frame);
            let spawned = Start {
                id,
                url: start.url,
                name: start.name,
                module: start.module,
                code: held,
                options,
                budget: self.options.budget,
                started: self.started,
                cookies: self.page.world_in(frame, |world| world.cookies.clone()),
                storage: self.page.world_in(frame, |world| world.storage.clone()),
                timers: self.options.timers,
                client: self.client.clone(),
                io: self.io.clone(),
            };
            self.workers.spawn(spawned);
        }
        for (id, sent) in posted {
            self.workers.post(id, sent);
        }
        for id in ended {
            self.workers.end(id);
        }
    }

    /// What the workers have said since they were last asked: their
    /// console, what they posted, and the errors nothing caught.
    fn hear_workers(&mut self) -> Result<bool, Stop> {
        let heard = self.workers.heard();
        let any = !heard.is_empty();
        for (id, said) in heard {
            match said {
                Said::Console(entry) => self.page.world(|world| world.log(entry.level, entry.text)),
                Said::Message(sent) => {
                    let heard = self.page.worker_event(id, WorkerEvent::Message(&sent));
                    self.note(heard);
                }
                Said::Uncaught(error) => {
                    let heard = self.page.worker_event(
                        id,
                        WorkerEvent::Error(WorkerError {
                            message: &error.message,
                            resource: error.resource.as_deref(),
                            line: error.line,
                            column: error.column,
                        }),
                    );
                    // A handler that cancels the event keeps it off the console.
                    if !matches!(heard, Ok(Some(false))) {
                        self.page.log(Level::Uncaught, error.text);
                    }
                    self.note(heard);
                }
                Said::Failed => {
                    let failed = self.page.worker_event(id, WorkerEvent::Failed);
                    self.note(failed);
                }
                Said::Idle(_) | Said::Exited => {}
            }
        }
        if self.page.terminating() {
            return Err(Stop::Terminated);
        }
        Ok(any)
    }

    /// What became of the service workers since this was last asked, for
    /// each frame that uses them.
    fn hear_services(&mut self) -> Result<(), Stop> {
        for (frame, news) in self.services.news() {
            match news {
                News::Console(entry) => self.page.log_in(frame, entry.level, entry.text),
                News::Event { kind, about, sent } => {
                    let heard = self.page.service_event(frame, kind, &about, sent.as_ref());
                    if let Err(error) = &heard
                        && !error.terminated
                    {
                        self.page.log_in(frame, Level::Uncaught, error.describe());
                    }
                    self.note(heard);
                    self.frames_changed = true;
                    if self.stopped.is_some() {
                        return Err(Stop::Terminated);
                    }
                    self.run_queued();
                }
            }
        }
        Ok(())
    }

    /// Run the timers that fall due, and what they queue, until the page is
    /// quiet, `settle` has passed, or the budget is spent. Every frame's
    /// timers, requests and messages count as the page's.
    fn run_timers(
        &mut self,
        awaited: Option<&stint_webapi::evaluation::Evaluation>,
        settle: Duration,
        // Asked now and then whether that will do.
        mut enough: Option<&mut dyn FnMut(&mut Self) -> bool>,
    ) {
        const ASKING: Duration = Duration::from_millis(10);
        let mut asked = Instant::now();
        let budget = self.options.budget;
        let until = Instant::now() + settle;
        let mut ran = 0;
        let mut imports = 0;
        // Those an earlier call left on their way go on.
        let mut downloads = std::mem::take(&mut self.downloads);
        downloads.renew();
        downloads.trace = self.options.trace_api;
        downloads.workers = self.services.shared();
        while self.stopped.is_none() {
            // Nothing the page does counts any more, but for what its caller
            // still waits for.
            if awaited.is_none() && self.is_leaving() {
                break;
            }
            if self.started.elapsed() >= budget.timeout {
                if self.coming
                    || downloads.active()
                    || self.workers.busy()
                    || self.services.at_work().0
                {
                    self.stopped = Some(Stop::Terminated);
                }
                break;
            }
            if let Some(enough) = enough.as_deref_mut()
                && asked.elapsed() >= ASKING
            {
                if enough(self) {
                    break;
                }
                asked = Instant::now();
            }
            self.start_workers();
            // Asked before they are heard: what a worker says before it goes
            // quiet has then been said in time.
            let working = self.workers.active();
            // What the page made of it, such as ending a worker, is seen to
            // in the next round.
            let answered = match self.hear_workers() {
                Ok(any) => any,
                Err(stop) => {
                    self.stopped = Some(stop);
                    break;
                }
            };
            if let Err(stop) = self.hear_services() {
                self.stopped = Some(stop);
                break;
            }
            self.look_after_written();
            let moved = self.look_after_frames();
            for frame in self.moved.drain(..) {
                downloads.forget(frame);
            }
            // What one went to may lead on.
            if moved {
                continue;
            }
            // What a frame posted to another is delivered as a task, as a
            // browser does.
            match self.page.deliver_posted() {
                Err(error) if error.terminated => {
                    self.stopped = Some(Stop::Terminated);
                    break;
                }
                Err(error) => self.page.log(Level::Uncaught, error.describe()),
                Ok(true) => {
                    self.frames_changed = true;
                    self.run_ready();
                    continue;
                }
                Ok(false) => {}
            }
            if let Some((frame, request)) = self.page.next_import() {
                imports += 1;
                if imports > budget.max_scripts {
                    self.stopped = Some(Stop::Limit);
                    break;
                }
                let source = stint_webapi::Source::External(request.url.clone());
                let others = self.page.world_in(frame, |world| world.modules.wanted());
                self.scripts(frame).ask(others);
                self.run(frame, |scripts| {
                    scripts.module(source, Some(request)).map(|_| ())
                });
                continue;
            }
            if !downloads.start(&mut self.page, self.client, self.io) {
                self.stopped = Some(Stop::Limit);
                break;
            }
            if let Some((frame, request, mut reply)) = downloads.poll() {
                if let Some(error) = reply.error.take() {
                    self.page.log_in(frame, Level::Error, error);
                }
                // The report is of one origin's GET endpoints.
                if self.options.trace_api
                    && !matches!(request.stage, "headers" | "chunk")
                    && request.call.method == "GET"
                    && !request.call.cross_origin
                    && self.outcome.api_calls.len() < crate::resources::MAX_CALLS
                {
                    let origin = self.page.world_in(frame, |w| w.origin());
                    self.outcome
                        .api_calls
                        .push(crate::resources::ApiCall::new(&origin, &request, &reply));
                }
                if let Err(e) = self.page.deliver_in(frame, request, reply) {
                    if e.terminated {
                        self.stopped = Some(Stop::Terminated);
                        break;
                    }
                    self.page.log_in(frame, Level::Uncaught, e.describe());
                }
                self.frames_changed = true;
                self.run_ready();
                continue;
            }
            if self.options.timers && ran < budget.max_timers {
                let (due, stopped) = self.page.due_timers_all(1);
                ran += due;
                if stopped {
                    self.stopped = Some(Stop::Terminated);
                    break;
                }
                if due > 0 {
                    self.frames_changed = true;
                    self.run_ready();
                    continue;
                }
            }
            self.run_ready();
            if self.page.waiting(downloads.active()) {
                continue;
            }
            // What the page asked of a worker always finishes. What a
            // worker asks for itself, its timers and fetches, waits as the
            // page's own timers do.
            let time_up = Instant::now() >= until && !awaited.is_some_and(|r| self.page.pending(r));
            let (asked, serving) = self.services.at_work();
            if !answered
                && !self.coming
                && !downloads.active()
                && !self.workers.waiting()
                && !asked
                && !((working || serving) && !time_up)
                && (!self.options.timers
                    || ran >= budget.max_timers
                    || time_up
                    || self.page.pending_timers() == 0)
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        self.downloads = downloads;
        self.outcome.timers += ran;
        self.outcome.pending_timers = self.page.pending_timers();
        self.settle();
    }
}

/// When the `content` of a `refresh` says to go, and where to.
fn refresh_of(content: &str) -> Option<(Duration, &str)> {
    let content = content.trim_start();
    let digits = content.len()
        - content
            .trim_start_matches(|c: char| c.is_ascii_digit())
            .len();
    let seconds = match &content[..digits] {
        "" if content.starts_with('.') => 0,
        seconds => seconds.parse().ok()?,
    };
    let rest = content[digits..].trim_start_matches(|c: char| c.is_ascii_digit() || c == '.');
    let to = rest.trim_start();
    let to = to.strip_prefix([';', ',']).unwrap_or(to).trim_start();
    if to.is_empty() || to.len() == content.len() {
        return None;
    }
    let named = to
        .get(..3)
        .filter(|name| name.eq_ignore_ascii_case("url"))
        .and_then(|_| to[3..].trim_start().strip_prefix('='));
    let to = named.unwrap_or(to).trim();
    let to = match to.chars().next() {
        Some(quote @ ('"' | '\'')) => to[1..].split(quote).next().unwrap_or_default(),
        _ => to,
    };
    Some((Duration::from_secs(seconds), to))
}

/// Whether the `body` has a handler that the end of the load runs.
fn body_has_handler(document: &Document) -> bool {
    document
        .elements_by_tag_name(document.document_node(), "body")
        .first()
        .is_some_and(|body| {
            ["onload", "onpageshow"]
                .iter()
                .any(|name| document.has_attribute(*body, name))
        })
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
    fn a_refresh_says_when_and_where() {
        let of = |content| refresh_of(content).map(|(after, to)| (after.as_secs(), to));
        assert_eq!(of("0;url=/two"), Some((0, "/two")));
        assert_eq!(of(" 3 ; URL = '/two?a=b' x"), Some((3, "/two?a=b")));
        assert_eq!(of("1.5, \"two\""), Some((1, "two")));
        assert_eq!(of("0 /two"), Some((0, "/two")));
        assert_eq!(of(".5;two"), Some((0, "two")));
        // Those without an address show the page again, or say nothing.
        for content in ["", "5", "5;", "x;url=/two", "url=/two"] {
            assert_eq!(of(content), None, "{content}");
        }
    }

    #[test]
    fn a_bot_check_refused_with_403_or_429_is_a_challenge() {
        let block = b"<title>Bloomberg - Are you a robot?</title><div id=\"px-captcha\"></div>";
        assert!(is_bot_check_page(403, block));
        assert!(is_bot_check_page(429, b"<h1>ARE YOU A ROBOT?</h1>"));
        let google = b"Our systems have detected unusual traffic from your computer network.";
        assert!(is_bot_check_page(429, google));
        assert!(!is_bot_check_page(429, b"Too many requests"));
        // The same text served with a success status is just a page.
        assert!(!is_bot_check_page(200, block));
        assert!(!is_bot_check_page(403, b"<h1>Forbidden</h1>"));
    }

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
