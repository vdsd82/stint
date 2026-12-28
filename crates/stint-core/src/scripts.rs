//! Running a document's scripts in the order the HTML standard gives them:
//! as the parser reaches them, with what they write back into the
//! document, and after the document for those that waited for it.

use stint_net::{Client, Destination, Request};
use stint_webapi::world::ScriptKind;
use stint_webapi::{Level, Script, Source, Target};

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

/// One entry request may overlap isolate creation. The normal module
/// loader consumes the result and still validates status and MIME type.
pub(crate) struct Preload {
    url: String,
    response: tokio::task::JoinHandle<Result<stint_net::Response, stint_net::NetError>>,
}

impl Drop for Preload {
    fn drop(&mut self) {
        self.response.abort();
    }
}

impl Preload {
    pub fn start(
        bytes: &[u8],
        document: &str,
        client: &Client,
        io: &tokio::runtime::Handle,
    ) -> Option<Self> {
        // Only the first script can be known before any script mutates the DOM.
        let parsed = stint_dom::parse_html(bytes);
        let key = *parsed.scripts.first()?;
        let doc = &parsed.document;
        if parsed.started.contains(&key)
            || parsed.inert.contains(&key)
            || !doc.is_html_element(key, "script")
            || !doc
                .attribute(key, "type")?
                .trim()
                .eq_ignore_ascii_case("module")
        {
            return None;
        }
        let base = url::Url::parse(document).ok()?;
        let src = doc.attribute(key, "src")?.trim();
        let target = base.join(src).ok()?;
        if src.is_empty() || target.origin() != base.origin() {
            return None;
        }
        let url = stint_webapi::modules::resolve_url(document, document, target.as_str())?;
        let request = Request::new(&url, Destination::Fetch).with_referrer(document);
        let client = client.clone();
        let response = io.spawn(async move { client.send(&request).await });
        Some(Self { url, response })
    }
}

/// Runs one load's scripts.
pub(crate) struct Scripts<'a> {
    page: &'a mut Page,
    client: &'a Client,
    io: &'a tokio::runtime::Handle,
    budget: Budget,
}

impl<'a> Scripts<'a> {
    pub fn new(page: &'a mut Page, client: &'a Client, io: &'a tokio::runtime::Handle) -> Self {
        let budget = page.budget();
        Self {
            page,
            client,
            io,
            budget,
        }
    }

    /// Run every script the parser has ready, and whatever they wrote into
    /// the document, until there is nothing more to run now.
    pub fn parser(&mut self) -> Result<(), Stop> {
        loop {
            let next = self.page.world(|world| {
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
            let next = self.page.world(|world| world.next_queued_script(external));
            let Some(script) = next else {
                return Ok(());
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
                && let Err(e) = self.page.world(|w| w.modules.add_map(&w.url, &code))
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
        self.page.world(|world| world.set_current_script(Some(key)));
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
        self.page.world(|world| world.set_current_script(None));
        result
    }

    /// Build the graph before linking to allow cycles and share dependencies.
    pub fn module(
        &mut self,
        source: Source,
        request: Option<stint_webapi::modules::Import>,
    ) -> Result<bool, Stop> {
        let document = self.page.url();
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
            let dependencies = if let Some(deps) = self.page.world(|w| w.modules.dependencies(&key))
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
                match self.page.compile_module(&key, base, &code) {
                    Ok(deps) => deps,
                    Err(e) if e.terminated => return Err(Stop::Terminated),
                    Err(e) => {
                        self.report(e.describe());
                        failed = true;
                        break;
                    }
                }
            };
            stack.extend(dependencies.into_iter().rev().map(|url| (url, None)));
        }
        if let Err(e) = self.page.run_module(&root, request, failed) {
            if e.terminated {
                return Err(Stop::Terminated);
            }
            self.report(e.describe());
            return Ok(false);
        }
        Ok(!failed)
    }

    /// Fire an event on a script element. `Err` when V8 stopped a listener.
    fn fired(&mut self, target: Target, kind: &str) -> Result<(), Stop> {
        match self.page.fire(target, kind, false) {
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
        let result = self.page.eval(code, name);
        // What it wrote goes back to the parser where it is.
        let open = self.page.world(|world| {
            let writes = world.take_writes();
            let open = world.is_parsing();
            for write in &writes {
                world.feed(write.as_bytes());
            }
            (writes.len(), open)
        });
        if open.0 > 0 && !open.1 {
            self.page.log(
                Level::Warn,
                "document.write() had no effect: the document is closed",
            );
        }
        match result {
            Ok(_) => Ok(()),
            Err(error) if error.terminated => Err(Stop::Terminated),
            Err(error) => {
                let text = format!("Uncaught {}", error.describe());
                self.page.log(Level::Uncaught, text);
                Ok(())
            }
        }
    }

    /// Fetch an external script's code. `Err(())` when it cannot run, after
    /// saying why on the console.
    fn fetch(&mut self, url: &str, module: bool) -> Result<String, ()> {
        let referrer = self.page.url();
        let origin = self.page.world(|w| w.origin());
        let cross = module
            && url::Url::parse(url).is_ok_and(|u| u.origin().ascii_serialization() != origin);
        let mut request = Request::new(
            url,
            if module {
                Destination::Fetch
            } else {
                Destination::Script
            },
        )
        .with_referrer(referrer);
        let anonymous;
        let transport = if cross {
            request = request.with_header("Origin", &origin);
            anonymous = self
                .client
                .anonymous()
                .map_err(|e| self.report(e.to_string()))?;
            &anonymous
        } else {
            self.client
        };
        let mut preload = if module
            && !cross
            && self
                .page
                .preload
                .as_ref()
                .is_some_and(|entry| entry.url == url)
        {
            self.page.preload.take()
        } else {
            None
        };
        let remaining = self.budget.remaining(self.page.elapsed());
        let response = self.io.block_on(async {
            tokio::time::timeout(remaining, async {
                if let Some(entry) = &mut preload
                    && let Ok(response) = (&mut entry.response).await
                {
                    return response;
                }
                transport.send(&request).await
            })
            .await
        });
        let response = match response {
            Err(_) => {
                self.report(format!("net::ERR_TIMED_OUT fetching {url}"));
                return Err(());
            }
            Ok(Err(error)) => {
                self.report(format!("net::ERR_FAILED fetching {url}: {error}"));
                return Err(());
            }
            Ok(Ok(response)) => response,
        };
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
                self.report(format!("CORS blocked module {url}"));
                return Err(());
            }
        }
        let status = response.status();
        let unsuccessful = !(200..300).contains(&status);
        if unsuccessful {
            self.page.log(
                Level::Error,
                format!(
                    "Failed to load resource: the server responded with a status of {status} {}",
                    status_text(status)
                ),
            );
        }
        if module
            && !response
                .mime()
                .is_some_and(stint_webapi::world::is_script_type)
        {
            self.report(format!("Expected JavaScript MIME type for module {url}"));
            return Err(());
        }
        if let Some(mime) = response.mime()
            && !executable(mime)
        {
            self.report(format!(
                "refused to execute {url}: its MIME type ({mime}) is not executable"
            ));
            return Err(());
        }
        if unsuccessful {
            return Err(());
        }
        let limit = self.budget.max_bytes;
        let body = self.io.block_on(async {
            tokio::time::timeout(
                self.budget.remaining(self.page.elapsed()),
                response.bytes(Some(limit)),
            )
            .await
        });
        match body {
            Ok(Ok(bytes)) => Ok(decode(&bytes)),
            Ok(Err(error)) => {
                self.report(format!("could not read {url}: {error}"));
                Err(())
            }
            Err(_) => {
                self.report(format!("net::ERR_TIMED_OUT reading {url}"));
                Err(())
            }
        }
    }

    /// Say on the console that a script could not run.
    fn report(&mut self, text: String) {
        self.page.log(Level::Error, text);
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
