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
use stint_net::{Client, Destination, Request, Watch};
use stint_webapi::storage::Storage;

type Action = Box<dyn FnOnce(&mut LivePage<'_>) + Send>;
type Navigation = Sender<Result<(String, u16), String>>;
/// Looks at the page after each thing it was asked, and while it works on
/// its own. It is told whether the page has nothing left to do.
pub type After = Arc<dyn Fn(&mut LivePage<'_>, bool) + Send + Sync>;
struct Load {
    request: Request,
    reply: Navigation,
    options: Options,
    watch: Option<Arc<dyn Watch>>,
    after: Option<After>,
}
enum Job {
    Load(Box<Load>),
    Run(Action),
}

/// Whether pages opened from now on show what their `iframe`s show, as a
/// browser started with `--frames` has it.
static FRAMES: AtomicBool = AtomicBool::new(false);

/// Whether pages opened from now on obey `robots.txt`, as a browser started
/// with `--obey-robots` has it.
static ROBOTS: AtomicBool = AtomicBool::new(false);

/// The settings pages are opened with, as the browser was told.
pub fn usual() -> Options {
    let mut options = Options {
        frames: FRAMES.load(Ordering::Relaxed),
        ..Default::default()
    };
    options.network.robots = ROBOTS.load(Ordering::Relaxed);
    options
}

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
    /// The session's cookies.
    pub fn cookies(&self) -> Result<&stint_net::Jar, String> {
        let client = self.client(&usual());
        client
            .and_then(Client::cookies)
            .ok_or_else(|| "The session keeps no cookies".into())
    }
    /// What there is at an address, as text a page has no part in: the
    /// status, and the first `most` bytes.
    pub fn get(
        &self,
        io: &tokio::runtime::Handle,
        options: &Options,
        url: &str,
        most: usize,
    ) -> Result<(u16, Vec<u8>), String> {
        let client = self.client(options).ok_or("No client")?;
        let client = client
            .variant(&options.identity, &options.network, None)
            .map_err(|e| e.to_string())?;
        let request = Request::new(url, Destination::Other);
        let read = async {
            let mut response = client.send(&request).await?;
            let body = response.body_mut().read_to_end(Some(most)).await?;
            Ok::<_, stint_net::NetError>((response.status(), body))
        };
        let read = async { tokio::time::timeout(options.budget.timeout, read).await };
        let read = io.block_on(read).map_err(|_| "Timed out")?;
        read.map_err(|e| e.to_string())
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

/// Load pages one after the other, each living until the next is asked for,
/// or the tab is gone.
fn work(io: &tokio::runtime::Handle, session: &Shared, rx: &mpsc::Receiver<Job>) {
    // The client the last load used, if it needed one of its own.
    let mut own: Option<Client> = None;
    let mut next = rx.recv();
    while let Ok(job) = next {
        let Job::Load(load) = job else {
            drop(job);
            next = rx.recv();
            continue;
        };
        let Load {
            request,
            reply,
            options,
            watch,
            after,
        } = *load;
        let shared = session.client(&options);
        let client = match shared {
            Some(shared)
                if watch.is_none()
                    && *shared.identity() == options.identity
                    && *shared.options() == options.network =>
            {
                Some(shared)
            }
            Some(shared) => {
                let base = own.as_ref().unwrap_or(shared);
                own = base
                    .variant(&options.identity, &options.network, watch)
                    .ok();
                own.as_ref()
            }
            None => None,
        };
        let mut loaded = false;
        next = Err(mpsc::RecvError);
        let controller = |page: &mut LivePage<'_>| {
            loaded = true;
            if after.is_some() {
                page.look_after();
            }
            let _ = reply.send(Ok((page.url().into(), page.status().unwrap_or(0))));
            // Whether the page has something of its own to do, which only a
            // tab somebody looks after goes on with between commands.
            let mut busy = after.is_some();
            next = loop {
                let job = if busy {
                    match rx.try_recv() {
                        Ok(job) => Ok(job),
                        Err(mpsc::TryRecvError::Disconnected) => Err(mpsc::RecvError),
                        Err(mpsc::TryRecvError::Empty) => {
                            busy = page.idle();
                            if let Some(after) = &after {
                                after(page, !busy);
                            }
                            match rx.recv_timeout(Duration::from_millis(4)) {
                                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                                Err(mpsc::RecvTimeoutError::Disconnected) => Err(mpsc::RecvError),
                                Ok(job) => Ok(job),
                            }
                        }
                    }
                } else {
                    rx.recv()
                };
                match job {
                    Ok(Job::Run(run)) => {
                        run(page);
                        busy = after.is_some();
                    }
                    other => break other,
                }
            };
        };
        let outcome = match client {
            Some(client) => inspect_with(io, &request, &options, client, controller),
            None => inspect(io, request.url(), &options, controller),
        };
        if !loaded {
            let why = outcome.error.unwrap_or_else(|| "Navigation failed".into());
            let _ = reply.send(Err(why));
            next = rx.recv();
        }
    }
}

pub struct Tab {
    tx: Sender<Job>,
    session: Shared,
    /// What the next loads go by, but for what the fields below say.
    pub options: Options,
    /// Asked about every request of the next loads.
    pub watch: Option<Arc<dyn Watch>>,
    pub after: Option<After>,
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
impl Tab {
    pub fn new(io: &tokio::runtime::Handle, session: Shared) -> Self {
        let (tx, rx) = mpsc::channel();
        // Pages this tab opens show their frames and obey `robots.txt` as
        // the browser was told.
        let options = Options {
            storage: Some(session.storage.clone()),
            service_workers: Some(session.service_workers.clone()),
            ..usual()
        };
        let io = io.clone();
        let shared = session.clone();
        std::thread::spawn(move || work(&io, &shared, &rx));
        Self {
            tx,
            session,
            options,
            watch: None,
            after: None,
            url: String::new(),
            status: 0,
            scripts: Default::default(),
            size: (1280, 720),
            trace: false,
            snapshot: None,
            settle: Duration::ZERO,
        }
    }
    pub fn session(&self) -> &Shared {
        &self.session
    }
    /// The settings of a tab nobody has changed.
    pub fn usual(&self) -> Options {
        Options {
            storage: self.options.storage.clone(),
            service_workers: Some(self.session.service_workers.clone()),
            ..usual()
        }
    }
    /// The cookies of the tab's session.
    pub fn cookies(&self) -> Result<&stint_net::Jar, String> {
        self.session.cookies()
    }
    /// Say whether the next loads go past the session's service workers.
    pub fn bypass_service_workers(&mut self, from_now_on: bool) {
        self.options.service_workers = (!from_now_on).then(|| self.session.service_workers.clone());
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
            // A script may also leave the page by writing its address.
            return Ok(match self.run(|page| page.take_leaving())? {
                Some(url) => Submitted::Form(
                    Request::new(&url, Destination::Document).with_referrer(&self.url),
                ),
                None => Submitted::Nothing,
            });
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
        let mut options = self.options.clone();
        options.init_scripts = vec![include_str!("layout.js").to_owned()];
        options.init_scripts.extend(self.scripts.values().cloned());
        options.viewport = Some(self.size);
        options.trace_api = self.trace;
        options.settle = self.settle;
        self.tx
            .send(Job::Load(Box::new(Load {
                request,
                reply: tx,
                options,
                watch: self.watch.clone(),
                after: self.after.clone(),
            })))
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
        let after = self.after.clone();
        self.tx
            .send(Job::Run(Box::new(move |page| {
                let answer = f(page);
                if let Some(after) = after {
                    after(page, false);
                }
                let _ = tx.send(answer);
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
