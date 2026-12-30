//! Running a document's scripts in the order the HTML standard gives them:
//! as the parser reaches them, with what they write back into the
//! document, and after the document for those that waited for it.

use std::future::Future;
use std::time::Duration;

use stint_net::{Client, Destination, Request};
use stint_webapi::blobs::Blob;
use stint_webapi::world::ScriptKind;
use stint_webapi::{Level, Script, Source, Target};

use crate::ahead::{Ahead, crosses};
use crate::budget::Budget;
use crate::page::Page;

/// Why scripts stopped running.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stop {
    /// The load ran more scripts than the budget allows.
    Limit,
    /// The watchdog cut one off, or the load ran out of time.
    Terminated,
}

/// What asking for a script brings: its code, or what the console is to say
/// of why there is none.
pub(crate) type Code = Result<String, Vec<String>>;

/// Ask for the script at `url` by `transport`, for the document or worker at
/// `page`, and see whether it may run.
pub(crate) async fn download(
    transport: &Client,
    url: &str,
    module: bool,
    page: &str,
    origin: &str,
    max_bytes: usize,
) -> Code {
    // A module from another origin is asked for as a CORS fetch.
    let cross = module && crosses(url, origin);
    let destination = if module {
        Destination::Fetch
    } else {
        Destination::Script
    };
    let mut request = Request::new(url, destination).with_referrer(page);
    if cross {
        request = request.with_header("Origin", origin);
    }
    let response = transport
        .send(&request)
        .await
        .map_err(|error| vec![format!("net::ERR_FAILED fetching {url}: {error}")])?;
    if cross {
        let mut allow = response
            .headers()
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("access-control-allow-origin"));
        if !allow
            .next()
            .is_some_and(|(_, v)| v.trim() == "*" || v.trim() == origin)
            || allow.next().is_some()
        {
            return Err(vec![format!("CORS blocked module {url}")]);
        }
    }
    let status = response.status();
    let mut wrong = Vec::new();
    if !(200..300).contains(&status) {
        wrong.push(format!(
            "Failed to load resource: the server responded with a status of {status} {}",
            status_text(status)
        ));
    }
    let mime = response.mime();
    if module && !mime.is_some_and(stint_webapi::world::is_script_type) {
        wrong.push(format!("Expected JavaScript MIME type for module {url}"));
    } else if let Some(mime) = mime
        && !executable(mime)
    {
        wrong.push(format!(
            "refused to execute {url}: its MIME type ({mime}) is not executable"
        ));
    }
    if !wrong.is_empty() {
        return Err(wrong);
    }
    match response.bytes(Some(max_bytes)).await {
        Ok(bytes) => Ok(decode(&bytes)),
        Err(error) => Err(vec![format!("could not read {url}: {error}")]),
    }
}

/// Runs one load's scripts, in one frame of its page.
pub(crate) struct Scripts<'a> {
    page: &'a mut Page,
    client: &'a Client,
    io: &'a tokio::runtime::Handle,
    budget: Budget,
    /// The frame whose scripts these are.
    frame: usize,
}

impl<'a> Scripts<'a> {
    pub fn new(
        page: &'a mut Page,
        client: &'a Client,
        io: &'a tokio::runtime::Handle,
        frame: usize,
    ) -> Self {
        let budget = page.budget();
        Self {
            page,
            client,
            io,
            budget,
            frame,
        }
    }

    /// Ask for scripts before their turn, so that they come side by side.
    pub fn ask(&mut self, scripts: impl IntoIterator<Item = (String, bool)>) {
        let page = self.page.url_in(self.frame);
        for (url, module) in scripts {
            self.page
                .ahead
                .ask(self.client, self.io, self.budget, &page, &url, module);
        }
    }

    /// Run every script the parser has ready, and whatever they wrote into
    /// the document, until there is nothing more to run now.
    pub fn parser(&mut self) -> Result<(), Stop> {
        loop {
            let next = self.page.world_in(self.frame, |world| {
                world.sync_scripts();
                world.next_parser_script()
            });
            let Some(script) = next else {
                return Ok(());
            };
            self.one(script)?;
        }
    }

    /// Run what scripts inserted, or deferred until the document was done,
    /// until nothing is left. An external script a script inserted waits
    /// for `external`: a browser fetches it while the parser goes on, and
    /// runs it once fetched, never where it was inserted.
    pub fn queued(&mut self, external: bool) -> Result<(), Stop> {
        loop {
            let waiting = self
                .page
                .world_in(self.frame, |world| world.queued_addresses());
            if waiting.len() > 1 {
                self.ask(waiting);
            }
            let next = self
                .page
                .world_in(self.frame, |world| world.next_queued_script(external));
            let Some(script) = next else {
                return Ok(());
            };
            self.one(script)?;
        }
    }

    /// Run those a script inserted whose code has come, as a browser does
    /// once the page is there: the page goes on while the others are on their
    /// way. Whether any still is.
    pub fn ready(&mut self) -> Result<bool, Stop> {
        loop {
            let waiting = self
                .page
                .world_in(self.frame, |world| world.queued_addresses());
            self.ask(waiting);
            let page = self.page.url_in(self.frame);
            let ahead = std::mem::take(&mut self.page.ahead);
            let next = self.page.world_in(self.frame, |world| {
                world.next_ready_script(|url, module| ahead.is_coming(&page, url, module))
            });
            self.page.ahead = ahead;
            let Some(script) = next else {
                return Ok(!self
                    .page
                    .world_in(self.frame, |world| world.queued_addresses())
                    .is_empty());
            };
            self.one(script)?;
        }
    }

    fn one(&mut self, script: Script) -> Result<(), Stop> {
        if self.page.elapsed() >= self.budget.timeout {
            return Err(Stop::Terminated);
        }
        let key = script.key;
        if script.kind == ScriptKind::ImportMap {
            if let Source::Inline(code) = script.source
                && let Err(e) = self
                    .page
                    .world_in(self.frame, |w| w.modules.add_map(&w.url, &code))
            {
                self.report(e);
            }
            return Ok(());
        }
        if script.kind == ScriptKind::Module {
            let ok = self.module(script.source, None)?;
            return self.fired(Target::Node(key), if ok { "load" } else { "error" });
        }
        let name = match &script.source {
            Source::Inline(_) => "<inline>".to_owned(),
            Source::External(url) => url.clone(),
        };
        self.page
            .world_in(self.frame, |world| world.set_current_script(Some(key)));
        let result = match script.source {
            Source::Inline(code) => self.evaluate(&code, &name),
            Source::External(url) => match self.fetch(&url, false) {
                // The load event comes once the script has run.
                Ok(code) => self
                    .evaluate(&code, &name)
                    .and_then(|()| self.fired(Target::Node(key), "load")),
                Err(()) if self.page.elapsed() >= self.budget.timeout => Err(Stop::Terminated),
                Err(()) => self.fired(Target::Node(key), "error"),
            },
        };
        self.page
            .world_in(self.frame, |world| world.set_current_script(None));
        result
    }

    /// Build the graph before linking to allow cycles and share dependencies.
    pub fn module(
        &mut self,
        source: Source,
        request: Option<stint_webapi::modules::Import>,
    ) -> Result<bool, Stop> {
        let document = self.page.url_in(self.frame);
        let (root, inline) = match source {
            Source::Inline(code) => (format!("inline:{}", self.page.scripts), Some(code)),
            Source::External(url) => (url, None),
        };
        let mut stack = vec![(root.clone(), inline)];
        let mut seen = std::collections::HashSet::new();
        let mut failed = false;
        while let Some((key, code)) = stack.pop() {
            if !seen.insert(key.clone()) {
                continue;
            }
            if self.page.elapsed() >= self.budget.timeout {
                return Err(Stop::Terminated);
            }
            let dependencies = if let Some(deps) = self
                .page
                .world_in(self.frame, |w| w.modules.dependencies(&key))
            {
                deps
            } else {
                if self.page.scripts >= self.budget.max_scripts {
                    return Err(Stop::Limit);
                }
                self.page.scripts += 1;
                let (base, code) = if let Some(code) = code {
                    (&document, code)
                } else {
                    if stint_webapi::modules::resolve_url(&document, &document, &key).is_none() {
                        self.report(format!("Unsupported module URL {key}"));
                        failed = true;
                        break;
                    }
                    let Ok(code) = self.fetch(&key, true) else {
                        failed = true;
                        break;
                    };
                    (&key, code)
                };
                match self.page.compile_module_in(self.frame, &key, base, &code) {
                    Ok(deps) => deps,
                    Err(e) if e.terminated => return Err(Stop::Terminated),
                    Err(e) => {
                        self.page.report_in(self.frame, &e);
                        failed = true;
                        break;
                    }
                }
            };
            let missing: Vec<_> = self.page.world_in(self.frame, |world| {
                let missing = |url: &&String| world.modules.dependencies(url).is_none();
                let missing = dependencies.iter().filter(missing);
                missing.map(|url| (url.clone(), true)).collect()
            });
            if missing.len() > 1 {
                self.ask(missing);
            }
            stack.extend(dependencies.into_iter().rev().map(|url| (url, None)));
        }
        if let Err(e) = self.page.run_module_in(self.frame, &root, request, failed) {
            if e.terminated {
                return Err(Stop::Terminated);
            }
            self.page.report_in(self.frame, &e);
            return Ok(false);
        }
        Ok(!failed)
    }

    /// Fire an event on a script element. `Err` when V8 stopped a listener.
    fn fired(&mut self, target: Target, kind: &str) -> Result<(), Stop> {
        match self.page.fire_in(self.frame, target, kind, false) {
            Err(error) if error.terminated => Err(Stop::Terminated),
            _ => Ok(()),
        }
    }

    /// Run one script's code, then the microtasks it queued, and feed what
    /// it wrote back to the parser.
    fn evaluate(&mut self, code: &str, name: &str) -> Result<(), Stop> {
        if self.page.scripts >= self.budget.max_scripts {
            return Err(Stop::Limit);
        }
        self.page.scripts += 1;
        let result = self.page.eval_in(self.frame, code, name);
        // What it wrote goes back to the parser where it is.
        let open = self.page.world_in(self.frame, |world| {
            let writes = world.take_writes();
            let open = world.is_parsing();
            for write in &writes {
                world.feed(write.as_bytes());
            }
            (writes.len(), open)
        });
        if open.0 > 0 && !open.1 {
            self.page.log_in(
                self.frame,
                Level::Warn,
                "document.write() had no effect: the document is closed",
            );
        }
        match result {
            Ok(_) => Ok(()),
            Err(error) if error.terminated => Err(Stop::Terminated),
            Err(error) => {
                self.page.report_in(self.frame, &error);
                Ok(())
            }
        }
    }

    /// Fetch an external script's code. `Err(())` when it cannot run, after
    /// saying why on the console.
    pub(crate) fn fetch(&mut self, url: &str, module: bool) -> Result<String, ()> {
        let page_url = self.page.url_in(self.frame);
        let origin = self.page.world_in(self.frame, |w| w.origin());
        // A blob URL is answered from what the page holds.
        let kept = url::Url::parse(url)
            .is_ok_and(|parsed| parsed.scheme() == "blob")
            .then(|| {
                self.page
                    .world_in(self.frame, |w| w.blobs.resolve(url).cloned())
            })
            .flatten();
        let mut ahead = std::mem::take(&mut self.page.ahead);
        let mut fetcher = Fetcher {
            client: self.client,
            io: self.io,
            budget: self.budget,
            elapsed: &|| self.page.elapsed(),
            stopped: &|| false,
            said: Vec::new(),
        };
        let site = Site {
            url: &page_url,
            origin: &origin,
        };
        let code = fetcher.script(url, module, site, kept, Some(&mut ahead));
        let said = std::mem::take(&mut fetcher.said);
        drop(fetcher);
        self.page.ahead = ahead;
        for (level, text) in said {
            self.page.log_in(self.frame, level, text);
        }
        code
    }

    /// Say on the console that a script could not run.
    fn report(&mut self, text: String) {
        self.page.log_in(self.frame, Level::Error, text);
    }
}

/// Where a script is run from, which says what its relative URLs mean and
/// what a server may send it: a page, or one of its workers.
#[derive(Clone, Copy)]
pub(crate) struct Site<'a> {
    /// The page or the worker that asks for the script.
    pub url: &'a str,
    pub origin: &'a str,
}

/// How long a wait for the network lasts at most before the fetch looks
/// at the clock, and at whether its load is being stopped.
const SLICE: Duration = Duration::from_millis(25);

/// Fetches scripts for whoever runs them, keeping what the console is to
/// say in `said` for the caller to pass on. The loader speaks for a page;
/// a worker's thread speaks for the worker.
pub(crate) struct Fetcher<'a> {
    pub client: &'a Client,
    pub io: &'a tokio::runtime::Handle,
    pub budget: Budget,
    /// How long the load has been going on.
    pub elapsed: &'a dyn Fn() -> Duration,
    /// Whether the load is being stopped, which ends any wait.
    pub stopped: &'a dyn Fn() -> bool,
    pub said: Vec<(Level, String)>,
}

impl Fetcher<'_> {
    /// The code of the script at `url`, or `Err(())` once the console has
    /// been told why not. `kept` is what a `blob:` URL holds, if the caller
    /// keeps the store it is under. `ahead` is what was asked for before,
    /// this script perhaps among it.
    pub fn script(
        &mut self,
        url: &str,
        module: bool,
        site: Site<'_>,
        kept: Option<Blob>,
        ahead: Option<&mut Ahead>,
    ) -> Result<String, ()> {
        if url::Url::parse(url).is_ok_and(|parsed| parsed.scheme() == "blob") {
            return self.held(url, module, kept);
        }
        let mut own = Ahead::default();
        let ahead = ahead.unwrap_or(&mut own);
        let mut coming = ahead.take(site.url, url, module);
        let transport = match ahead.transport(self.client, site.origin, url, module) {
            Ok(transport) => transport,
            Err(error) => {
                self.say(Level::Error, error.to_string());
                return Err(());
            }
        };
        let max_bytes = self.budget.max_bytes;
        let code = self.wait(async {
            if let Some(coming) = &mut coming
                && let Ok(code) = (&mut coming.task).await
            {
                return code;
            }
            download(&transport, url, module, site.url, site.origin, max_bytes).await
        });
        match code {
            Some(Ok(code)) => Ok(code),
            Some(Err(wrong)) => {
                for text in wrong {
                    self.say(Level::Error, text);
                }
                Err(())
            }
            None => {
                self.say(Level::Error, format!("net::ERR_TIMED_OUT fetching {url}"));
                Err(())
            }
        }
    }

    /// Run what a blob URL holds, under the rules a server's answer meets:
    /// a module must say it is JavaScript, and neither runs as a type a
    /// browser refuses outright.
    fn held(&mut self, url: &str, module: bool, kept: Option<Blob>) -> Result<String, ()> {
        let Some(blob) = kept else {
            self.say(
                Level::Error,
                format!("net::ERR_FILE_NOT_FOUND fetching {url}"),
            );
            return Err(());
        };
        let kind = blob.kind.as_str();
        if module && !stint_webapi::world::is_script_type(kind) {
            self.say(
                Level::Error,
                format!("Expected JavaScript MIME type for module {url}"),
            );
            return Err(());
        }
        if !kind.is_empty() && !executable(kind) {
            self.say(
                Level::Error,
                format!("refused to execute {url}: its MIME type ({kind}) is not executable"),
            );
            return Err(());
        }
        Ok(decode(&blob.bytes))
    }

    /// Wait for `future`, looking up at least every [`SLICE`], until it is
    /// done. `None` when the load ran out of time, or is being stopped.
    fn wait<T>(&self, future: impl Future<Output = T>) -> Option<T> {
        let mut future = Box::pin(future);
        loop {
            let left = self.budget.remaining((self.elapsed)());
            if left.is_zero() || (self.stopped)() {
                return None;
            }
            // The timer is made inside the runtime's context, as it must be.
            let slice = left.min(SLICE);
            match self
                .io
                .block_on(async { tokio::time::timeout(slice, future.as_mut()).await })
            {
                Ok(value) => return Some(value),
                Err(_elapsed) => continue,
            }
        }
    }

    fn say(&mut self, level: Level, text: String) {
        self.said.push((level, text));
    }
}

/// Whether a response of this MIME type may run as a script. Browsers
/// refuse a few types outright, whatever a server says; anything else,
/// and a missing type, runs.
fn executable(mime: &str) -> bool {
    let mime = mime.to_ascii_lowercase();
    let refused = [
        "text/html",
        "text/plain",
        "text/csv",
        "text/xml",
        "application/json",
        "application/xml",
        "image/",
        "audio/",
        "video/",
    ];
    !refused.iter().any(|type_| mime.starts_with(type_))
}

/// Text as UTF-8, whatever encoding it arrived in, without a byte order mark.
pub(crate) fn decode(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    String::from_utf8_lossy(bytes).into_owned()
}

/// The usual reason phrase of a status code, for the console.
fn status_text(status: u16) -> &'static str {
    match status {
        200 => "(OK)",
        201 => "(Created)",
        202 => "(Accepted)",
        204 => "(No Content)",
        301 => "(Moved Permanently)",
        302 => "(Found)",
        303 => "(See Other)",
        304 => "(Not Modified)",
        307 => "(Temporary Redirect)",
        308 => "(Permanent Redirect)",
        400 => "(Bad Request)",
        401 => "(Unauthorized)",
        403 => "(Forbidden)",
        404 => "(Not Found)",
        405 => "(Method Not Allowed)",
        408 => "(Request Timeout)",
        410 => "(Gone)",
        413 => "(Payload Too Large)",
        418 => "(I'm a teapot)",
        429 => "(Too Many Requests)",
        500 => "(Internal Server Error)",
        501 => "(Not Implemented)",
        502 => "(Bad Gateway)",
        503 => "(Service Unavailable)",
        504 => "(Gateway Timeout)",
        _ => "",
    }
}
