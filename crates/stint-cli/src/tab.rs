//! V8 isolates stay on their owner thread. Commands and owned results cross
//! the channel, never V8 handles. Dropping the last sender closes a tab.
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Sender},
};
use std::time::Duration;
use stint_core::{
    Options,
    loader::{LivePage, inspect, inspect_with},
};
use stint_net::{Client, Destination, Request};
use stint_webapi::storage::Storage;

type Action = Box<dyn FnOnce(&mut LivePage<'_>) + Send>;
type Navigation = Sender<Result<(String, u16), String>>;
enum Job {
    Load(
        Box<Request>,
        Navigation,
        Vec<String>,
        (u32, u32),
        bool,
        Duration,
    ),
    Run(Action),
}

/// Whether pages opened from now on show what their `iframe`s show, as a
/// browser started with `--frames` has it.
static FRAMES: AtomicBool = AtomicBool::new(false);

/// Whether pages opened from now on obey `robots.txt`, as a browser started
/// with `--obey-robots` has it.
static ROBOTS: AtomicBool = AtomicBool::new(false);

/// What the tabs of one browser context share, and a login lives in: local
/// storage, the service workers, and the client with its cookies and connections.
#[derive(Clone, Default)]
pub struct Shared {
    storage: Storage,
    service_workers: stint_core::ServiceWorkers,
    /// Made by the first load that needs it.
    client: Arc<OnceLock<Client>>,
}
impl Shared {
    pub fn new_tab(&self) -> Self {
        Self {
            storage: self.storage.new_tab(),
            service_workers: self.service_workers.clone(),
            client: self.client.clone(),
        }
    }
    fn client(&self, options: &Options) -> Option<&Client> {
        if self.client.get().is_none() {
            // An error is left for the load to meet and report.
            let client = Client::new(options.identity.clone(), &options.network).ok()?;
            let _ = self.client.set(client);
        }
        self.client.get()
    }
}

/// What came of a page's forms.
pub enum Submitted {
    Nothing,
    Form(Request),
    /// A field that has to be filled in first.
    Missing(String),
}

pub enum Followed {
    Opened,
    Stayed,
    Missing(String),
}

pub struct Tab {
    tx: Sender<Job>,
    pub url: String,
    pub status: u16,
    pub scripts: std::collections::BTreeMap<u64, String>,
    pub size: (u32, u32),
    /// Whether the next loads record the requests their pages make.
    pub trace: bool,
    pub snapshot: Option<crate::snapshot::Snapshot>,
    /// How long the next loads keep running their pages' timers.
    pub settle: Duration,
}
fn control(
    io: &tokio::runtime::Handle,
    request: &Request,
    options: &Options,
    session: &Shared,
    controller: impl FnOnce(&mut LivePage<'_>),
) -> stint_core::LoadOutcome {
    match session.client(options) {
        Some(client) => inspect_with(io, request, options, client, controller),
        None => inspect(io, request.url(), options, controller),
    }
}
impl Tab {
    pub fn new(io: &tokio::runtime::Handle, session: Shared) -> Self {
        let (tx, rx) = mpsc::channel();
        // Pages this tab opens show their frames and obey `robots.txt` as
        // the browser was told.
        let frames = FRAMES.load(Ordering::Relaxed);
        let robots = ROBOTS.load(Ordering::Relaxed);
        let io = io.clone();
        std::thread::spawn(move || {
            let mut options = Options {
                storage: Some(session.storage.clone()),
                service_workers: Some(session.service_workers.clone()),
                ..Default::default()
            };
            let mut next = rx.recv();
            while let Ok(job) = next {
                let Job::Load(request, reply, init, size, trace, settle) = job else {
                    drop(job);
                    next = rx.recv();
                    continue;
                };
                options.init_scripts = vec![include_str!("layout.js").to_owned()];
                options.init_scripts.extend(init);
                options.viewport = Some(size);
                options.trace_api = trace;
                options.settle = settle;
                options.frames = frames;
                options.network.robots = robots;
                let mut loaded = false;
                next = Err(mpsc::RecvError);
                let outcome = control(&io, &request, &options, &session, |page| {
                    loaded = true;
                    let _ = reply.send(Ok((page.url().into(), page.status().unwrap_or(0))));
                    loop {
                        match rx.recv() {
                            Ok(Job::Run(f)) => f(page),
                            other => {
                                next = other;
                                break;
                            }
                        }
                    }
                });
                if !loaded {
                    let _ = reply.send(Err(outcome
                        .error
                        .unwrap_or_else(|| "Navigation failed".into())));
                    next = rx.recv();
                }
            }
        });
        Self {
            tx,
            url: String::new(),
            status: 0,
            scripts: Default::default(),
            size: (1280, 720),
            trace: false,
            snapshot: None,
            settle: Duration::ZERO,
        }
    }
    /// Say whether pages opened from now on, in any tab, show what their
    /// `iframe`s show.
    pub fn show_frames(from_now_on: bool) {
        FRAMES.store(from_now_on, Ordering::Relaxed);
    }
    /// Say whether pages opened from now on, in any tab, obey `robots.txt`.
    pub fn obey_robots(from_now_on: bool) {
        ROBOTS.store(from_now_on, Ordering::Relaxed);
    }
    pub fn load(&mut self, url: &str) -> Result<(), String> {
        self.open(Request::new(url, Destination::Document))
    }
    /// The form the page has submitted since this was last asked, if it may
    /// be sent. As in a browser, sending one to another site takes a click
    /// or a key press: a script alone cannot do that here, since the tab's
    /// cookies would go with it.
    pub fn submitted(&self, by_hand: bool) -> Result<Submitted, String> {
        if self.url.is_empty() {
            return Ok(Submitted::Nothing);
        }
        let form = crate::query::evaluate(self, "globalThis.__stintSubmitted?.()".into())?;
        if let Some(name) = form["missing"].as_str() {
            return Ok(Submitted::Missing(name.into()));
        }
        let Some(url) = form["url"].as_str() else {
            return Ok(Submitted::Nothing);
        };
        let parse = |url: &str| url::Url::parse(url).map_err(|e| e.to_string());
        let (from, to) = (parse(&self.url)?, parse(url)?);
        if !matches!(to.scheme(), "http" | "https") {
            return Err("The form was not sent: its address is not HTTP".into());
        }
        if from.scheme() == "https" && to.scheme() == "http" {
            return Err("The form was not sent: it would leave HTTPS for HTTP".into());
        }
        if !by_hand && from.origin() != to.origin() {
            return Err(format!(
                "The form was not sent: a script tried to submit it to {}",
                to.origin().ascii_serialization()
            ));
        }
        let mut request = Request::new(url, Destination::Document).with_referrer(&self.url);
        if let (Some(mime), Some(encoded)) = (form["mime"].as_str(), form["base64"].as_str()) {
            use base64::Engine;
            let data = base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .map_err(|e| e.to_string())?;
            request = request.with_header("content-type", mime).with_body(data);
        } else if let (Some(mime), Some(body)) = (form["mime"].as_str(), form["body"].as_str()) {
            request = request.with_form(mime, body);
        }
        Ok(Submitted::Form(request))
    }
    /// Open what the page has submitted. The name of a field that has to be
    /// filled in first, if that is what stopped it.
    pub fn follow(&mut self, by_hand: bool) -> Result<Followed, String> {
        Ok(match self.submitted(by_hand)? {
            Submitted::Form(request) => {
                self.open(request)?;
                Followed::Opened
            }
            Submitted::Nothing => Followed::Stayed,
            Submitted::Missing(name) => Followed::Missing(name),
        })
    }
    pub fn open(&mut self, request: Request) -> Result<(), String> {
        self.snapshot = None;
        self.url.clear();
        self.status = 0;
        let (tx, rx) = mpsc::channel();
        self.tx
            .send(Job::Load(
                Box::new(request),
                tx,
                self.scripts.values().cloned().collect(),
                self.size,
                self.trace,
                self.settle,
            ))
            .map_err(|_| "Tab closed")?;
        (self.url, self.status) = rx.recv().map_err(|_| "Tab closed")??;
        Ok(())
    }
    pub fn run<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut LivePage<'_>) -> T + Send + 'static,
    ) -> Result<T, String> {
        if self.url.is_empty() {
            return Err("No active page".into());
        }
        let (tx, rx) = mpsc::channel();
        self.tx
            .send(Job::Run(Box::new(move |page| {
                let _ = tx.send(f(page));
            })))
            .map_err(|_| "Tab closed")?;
        rx.recv().map_err(|_| "No active page".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stint_testing::{FixtureServer, Route};

    #[test]
    fn tabs_of_a_session_share_its_service_workers() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let server = runtime
            .block_on(FixtureServer::start(vec![
                (
                    "/",
                    Route::html("<script>navigator.serviceWorker.register('/sw.js')</script>"),
                ),
                (
                    "/sw.js",
                    Route::script(
                        "let count = 0;
                         onfetch = e => e.respondWith(new Response(`answer ${++count}`));",
                    ),
                ),
                ("/plain", Route::html("<p>plain")),
            ]))
            .unwrap();
        let session = Shared::default();
        let ask = |tab: &Tab| {
            crate::query::evaluate(tab, "fetch('/count').then(r => r.text())".into()).unwrap()
        };
        let mut tab = Tab::new(runtime.handle(), session.clone());
        tab.load(&server.url("/")).unwrap();
        // The page that registered it is not served by it.
        assert_eq!(ask(&tab), "not found");
        // The worker's state outlasts the page, and serves scripts that a
        // caller runs in a page whose load is over.
        tab.load(&server.url("/plain")).unwrap();
        assert_eq!(ask(&tab), "answer 1");
        assert_eq!(ask(&tab), "answer 2");
        let mut other = Tab::new(runtime.handle(), session.new_tab());
        other.load(&server.url("/plain")).unwrap();
        assert_eq!(ask(&other), "answer 3");
        drop(tab);
        assert_eq!(ask(&other), "answer 4");
        // Another session has its own, or none.
        let mut stranger = Tab::new(runtime.handle(), Shared::default());
        stranger.load(&server.url("/plain")).unwrap();
        assert_eq!(ask(&stranger), "not found");
    }
}
