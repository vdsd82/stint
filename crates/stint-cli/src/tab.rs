//! V8 isolates stay on their owner thread. Commands and owned results cross
//! the channel, never V8 handles. Dropping the last sender closes a tab.
use std::sync::{
    Arc, OnceLock,
    mpsc::{self, Sender},
};
use std::time::Duration;
use stint_core::{
    Options,
    loader::{self, Arrived, LivePage, inspect, inspect_with},
};
use stint_net::{Client, Destination, Request, Watch};
use stint_webapi::storage::Storage;

type Action = Box<dyn FnOnce(&mut LivePage<'_>) + Send>;
type Navigation = Sender<Result<Landing, String>>;
/// Looks at the page after each thing it was asked, and while it works on
/// its own. It is told whether the page has nothing left to do.
pub type After = Arc<dyn Fn(&mut LivePage<'_>, bool) + Send + Sync>;
struct Load {
    request: Request,
    /// Save what comes, by this name unless it has one.
    save: Option<String>,
    reply: Navigation,
    options: Options,
    watch: Option<Arc<dyn Watch>>,
    after: Option<After>,
}
/// A load whose document has begun to arrive.
struct Begun {
    load: Load,
    client: Option<Client>,
    arrived: Option<Arrived>,
}
enum Job {
    Load(Box<Load>),
    Begun(Box<Begun>),
    Run(Action),
}
/// Where a load ended.
enum Landing {
    Page(String, u16),
    File(File),
}

/// Something a page gave to save.
#[derive(Clone, Debug)]
pub struct File {
    pub url: String,
    pub name: String,
    pub mime: String,
    pub bytes: Arc<Vec<u8>>,
}
impl File {
    /// The most of one file a tab keeps.
    pub const MOST: u64 = 64 << 20;
    /// What a client is told of it.
    pub fn about(&self) -> serde_json::Value {
        serde_json::json!({"name":self.name,"type":self.mime,"size":self.bytes.len(),"url":self.url})
    }
    pub fn read(io: &tokio::runtime::Handle, arrived: Arrived, name: &str) -> Result<Self, String> {
        // The server's own name for it goes before the link's.
        let own = arrived.name();
        let name = match loader::safe_name(name) {
            Some(name) if !arrived.is_file() => name,
            _ => own,
        };
        let (url, mime) = (arrived.url().to_owned(), arrived.mime().unwrap_or(""));
        let mime = mime.to_owned();
        let mut bytes = Vec::new();
        arrived.save(io, Self::MOST, |part| {
            bytes.extend_from_slice(part);
            Ok(())
        })?;
        Ok(Self {
            url,
            name,
            mime,
            bytes: Arc::new(bytes),
        })
    }
}

/// The settings the browser was started with.
static TOLD: OnceLock<Options> = OnceLock::new();

/// Open pages this way from now on, as only the first call can say.
pub fn begin(options: Options) {
    let _ = TOLD.set(options);
}

/// The settings pages are opened with, as the browser was told.
pub fn usual() -> Options {
    Options {
        // Never those of another session.
        service_workers: Some(Default::default()),
        ..TOLD.get().cloned().unwrap_or_default()
    }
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
    /// Ask for a file, as this session.
    pub fn ask(
        &self,
        io: &tokio::runtime::Handle,
        options: &Options,
        url: &str,
    ) -> Result<Arrived, String> {
        let client = self.client(options).ok_or("No client")?;
        let client = client
            .variant(&options.identity, &options.network, None)
            .map_err(|e| e.to_string())?;
        loader::ask(
            io,
            &Request::new(url, Destination::Document),
            options,
            &client,
        )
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
    /// A file to save, and what the page calls it.
    Save(Request, String),
    /// A field that has to be filled in first.
    Missing(String),
}

pub enum Followed {
    Opened,
    /// What was there was a file, which the tab has now, and not a page.
    Saved,
    Stayed,
    Missing(String),
}

/// What became of asking for a document.
enum Prepared {
    Begun(Box<Begun>),
    /// It was a file. The page before it stays.
    Saved,
    Failed,
}

/// Ask for a document with the client it needs, while the page before it
/// is still there. `last` is the client of that page, if it had its own.
fn prepare(
    io: &tokio::runtime::Handle,
    session: &Shared,
    last: Option<&Client>,
    mut load: Load,
) -> Prepared {
    let options = &load.options;
    let client = session.client(options).and_then(|shared| {
        if load.watch.is_none()
            && *shared.identity() == options.identity
            && *shared.options() == options.network
        {
            return Some(shared.clone());
        }
        let base = last.unwrap_or(shared);
        base.variant(&options.identity, &options.network, load.watch.take())
            .ok()
    });
    let mut arrived = None;
    if let Some(client) = &client
        && load.request.url() != "about:blank"
    {
        match loader::ask(io, &load.request, options, client) {
            Ok(found) if load.save.is_some() || found.is_file() => {
                let file = File::read(io, found, load.save.as_deref().unwrap_or(""));
                let _ = load.reply.send(file.map(Landing::File));
                return Prepared::Saved;
            }
            Ok(found) => arrived = Some(found),
            Err(why) => {
                let _ = load.reply.send(Err(why));
                return Prepared::Failed;
            }
        }
    }
    Prepared::Begun(Box::new(Begun {
        load,
        client,
        arrived,
    }))
}

/// Load pages one after the other, each living until the next has begun to
/// arrive, or the tab is gone.
fn work(io: &tokio::runtime::Handle, session: &Shared, rx: &mpsc::Receiver<Job>) {
    // The client the last load used.
    let mut last: Option<Client> = None;
    let mut next = rx.recv();
    while let Ok(job) = next {
        let begun = match job {
            Job::Begun(begun) => begun,
            Job::Load(load) => match prepare(io, session, last.as_ref(), *load) {
                Prepared::Begun(begun) => begun,
                _ => {
                    next = rx.recv();
                    continue;
                }
            },
            Job::Run(_) => {
                next = rx.recv();
                continue;
            }
        };
        let Begun {
            load:
                Load {
                    request,
                    reply,
                    options,
                    after,
                    ..
                },
            client,
            arrived,
        } = *begun;
        let mut loaded = false;
        next = Err(mpsc::RecvError);
        let controller = |page: &mut LivePage<'_>| {
            loaded = true;
            if after.is_some() {
                page.look_after();
            }
            let landing = Landing::Page(page.url().into(), page.status().unwrap_or(0));
            let _ = reply.send(Ok(landing));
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
                    Ok(Job::Load(load)) => match prepare(io, session, client.as_ref(), *load) {
                        Prepared::Begun(begun) => break Ok(Job::Begun(begun)),
                        Prepared::Saved => busy = after.is_some(),
                        Prepared::Failed => break rx.recv(),
                    },
                    other => break other,
                }
            };
        };
        let outcome = match &client {
            Some(client) => inspect_with(io, &request, &options, client, arrived, controller),
            None => inspect(io, request.url(), &options, controller),
        };
        if !loaded {
            let why = outcome.error.unwrap_or_else(|| "Navigation failed".into());
            let _ = reply.send(Err(why));
            next = rx.recv();
        }
        last = client;
    }
}

/// The request for what a document at `from` has submitted, to be shown in
/// place of what is at `over`, if it may be sent.
fn asked_by(
    form: &serde_json::Value,
    from: &str,
    over: &str,
    by_hand: bool,
) -> Result<Request, String> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let url = form["url"].as_str().unwrap_or("");
    let parse = |url: &str| url::Url::parse(url).map_err(|e| e.to_string());
    let (site, to) = (parse(over)?, parse(url)?);
    if !matches!(to.scheme(), "http" | "https") {
        return Err("The form was not sent: its address is not HTTP".into());
    }
    if (from.starts_with("https:") || site.scheme() == "https") && to.scheme() == "http" {
        return Err("The form was not sent: it would leave HTTPS for HTTP".into());
    }
    if !by_hand && site.origin() != to.origin() {
        return Err(format!(
            "The form was not sent: a script tried to submit it to {}",
            to.origin().ascii_serialization()
        ));
    }
    let request = Request::new(url, Destination::Document).with_referrer(from);
    Ok(
        if let (Some(mime), Some(encoded)) = (form["mime"].as_str(), form["base64"].as_str()) {
            let data = STANDARD.decode(encoded).map_err(|e| e.to_string())?;
            request.with_header("content-type", mime).with_body(data)
        } else if let (Some(mime), Some(body)) = (form["mime"].as_str(), form["body"].as_str()) {
            request.with_form(mime, body)
        } else {
            request
        },
    )
}

/// What becomes of the page for such a request. As in a browser, a link
/// names what another site has only if that says it is a file.
fn leading(form: &serde_json::Value, from: &str, request: Request) -> Submitted {
    let origin = |url: &str| url::Url::parse(url).map(|url| url.origin()).ok();
    match form["save"].as_str() {
        Some(name) if origin(from) == origin(request.url()) => {
            Submitted::Save(request, name.to_owned())
        }
        _ => Submitted::Form(request),
    }
}

/// The media feature that tells dark from light.
pub const SCHEME: &str = "prefers-color-scheme";

pub struct Tab {
    io: tokio::runtime::Handle,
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
    /// What media queries are told, beside what is so: `media` for the type,
    /// and features by their names.
    pub media: std::collections::BTreeMap<String, String>,
    /// The files its pages gave, until somebody takes them.
    pub files: Vec<File>,
    /// What its pages opened beside themselves, for whoever has the tab to
    /// open or to leave: the number of each window, and its address. One
    /// that comes again has another page.
    pub opened: Vec<(u64, String)>,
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
        let (own, shared) = (io.clone(), session.clone());
        std::thread::spawn(move || work(&own, &shared, &rx));
        Self {
            io: io.clone(),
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
            media: Default::default(),
            files: Vec::new(),
            opened: Vec::new(),
        }
    }
    pub fn prefers_dark(&self) -> bool {
        self.media
            .get(SCHEME)
            .is_some_and(|scheme| scheme == "dark")
    }
    /// The script that tells a page of [`Tab::media`].
    fn media_script(&self) -> String {
        format!(
            "Object.defineProperty(globalThis,'__stintMedia',{{value:{},configurable:true}});dispatchEvent(new Event('__stintmedia'));",
            serde_json::json!(self.media)
        )
    }
    /// Have the open page see what [`Tab::media`] says now.
    pub fn tell_media(&self) -> Result<(), String> {
        if self.url.is_empty() {
            return Ok(());
        }
        crate::query::evaluate(self, self.media_script() + "true").map(drop)
    }
    pub fn io(&self) -> &tokio::runtime::Handle {
        &self.io
    }
    /// Open a page and record what it asks for, then and later.
    pub fn recorded(&mut self, url: &str) -> Result<stint_net::Recording, String> {
        let record = stint_net::Recording::default();
        let before = self.watch.replace(Arc::new(record.clone()));
        let loaded = self.load(url);
        self.watch = before;
        loaded.map(|()| record)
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
    /// Open a page. A file is no page, though the tab keeps it.
    pub fn load(&mut self, url: &str) -> Result<(), String> {
        match self.open(Request::new(url, Destination::Document))? {
            Followed::Saved => Err(format!(
                "That is a file and not a page: {}",
                self.files
                    .last()
                    .map_or(serde_json::Value::Null, File::about)
            )),
            _ => Ok(()),
        }
    }
    /// Keep a file, and let the oldest go when there is no room.
    fn keep(&mut self, file: File) {
        self.files.push(file);
        let mut room = 4 * File::MOST as usize;
        let fits = self.files.iter().rev().take_while(|file| {
            let fits = file.bytes.len() <= room;
            room = room.saturating_sub(file.bytes.len());
            fits
        });
        let gone = self.files.len() - fits.count().min(100);
        self.files.drain(..gone);
    }
    /// The form the page has submitted since this was last asked, if it may
    /// be sent. As in a browser, sending one to another site takes a click
    /// or a key press: a script alone cannot do that here, since the tab's
    /// cookies would go with it.
    pub fn submitted(&mut self, by_hand: bool) -> Result<Submitted, String> {
        if self.url.is_empty() {
            return Ok(Submitted::Nothing);
        }
        const ASK: &str = "[globalThis.__stintSubmitted?.(),globalThis.__stintOpened?.()]";
        let mut told = crate::query::evaluate(self, ASK.into())?;
        self.beside(&told[1].take())?;
        let form = told[0].take();
        if let Some(name) = form["missing"].as_str() {
            return Ok(Submitted::Missing(name.into()));
        }
        if form["url"].is_string() {
            let from = self.url.clone();
            let request = asked_by(&form, &from, &from, by_hand)?;
            return match form["into"].as_str() {
                Some(name) => self.move_frame(name, request),
                None => Ok(leading(&form, &from, request)),
            };
        }
        // A script may also leave the page by writing its address.
        if let Some(to) = self.run(|page| page.take_leaving())? {
            if to.form {
                // The same rules as for one that waits in the tab.
                asked_by(
                    &serde_json::json!({"url": to.url}),
                    &self.url,
                    &self.url,
                    by_hand,
                )?;
            }
            let mut request = loader::request_for(to, &self.url, Destination::Document);
            if by_hand {
                request = request.with_credentials(stint_net::Credentials::All);
            }
            return Ok(Submitted::Form(request));
        }
        if !self.options.frames {
            return Ok(Submitted::Nothing);
        }
        // Its frames ask for themselves, or for a frame over them.
        for info in self.run(|page| page.frames())? {
            let document = info.document;
            let told = self.run(move |page| {
                page.within(document, |page| {
                    page.peek(&format!("JSON.stringify({ASK})"))
                })
            })?;
            let Some(Some(stint_js::JsValue::String(told))) = told else {
                continue;
            };
            let mut told: serde_json::Value =
                serde_json::from_str(&told).map_err(|e| e.to_string())?;
            self.beside(&told[1].take())?;
            let form = told[0].take();
            if let Some(name) = form["missing"].as_str() {
                return Ok(Submitted::Missing(name.into()));
            }
            if !form["url"].is_string() {
                continue;
            }
            let outer = match form["up"].as_str() {
                Some("top") => Some(0),
                Some(_) => Some(info.over),
                None => None,
            };
            if outer == Some(0) {
                // Only the page's own site, or somebody's hand, may have it
                // go to another.
                let request = asked_by(&form, &info.url, &self.url, by_hand)?;
                return Ok(leading(&form, &info.url, request));
            }
            let request = asked_by(&form, &info.url, &info.url, by_hand)?;
            if form["save"].is_string() {
                return Ok(leading(&form, &info.url, request));
            }
            if let Some(name) = form["into"].as_str() {
                return self.move_frame(name, request);
            }
            let request = request.shown_in_frame();
            self.run(move |page| {
                let frames = page.frames();
                let outer = outer.and_then(|outer| frames.iter().find(|info| info.frame == outer));
                page.move_frame(outer.map_or(document, |outer| outer.document), request)
            })??;
        }
        Ok(Submitted::Nothing)
    }
    /// Show what was asked for in the frame that goes by a name.
    fn move_frame(&mut self, name: &str, request: Request) -> Result<Submitted, String> {
        let (name, request) = (name.to_owned(), request.shown_in_frame());
        self.run(move |page| {
            let frames = page.frames();
            let frame = frames.iter().find(|info| info.name == name);
            let frame = frame.ok_or("No such frame")?;
            page.move_frame(frame.document, request)
        })??;
        Ok(Submitted::Nothing)
    }
    /// Note the windows a document opened, and keep the files it made.
    fn beside(&mut self, told: &serde_json::Value) -> Result<(), String> {
        use base64::{Engine, engine::general_purpose::STANDARD};
        for window in told[0].as_array().into_iter().flatten() {
            if let (Some(number), Some(url)) = (window[0].as_u64(), window[1].as_str()) {
                self.opened.retain(|(other, _)| *other != number);
                self.opened.push((number, url.to_owned()));
            }
        }
        for file in told[1].as_array().into_iter().flatten() {
            let bytes = STANDARD.decode(file["base64"].as_str().unwrap_or(""));
            let name = loader::safe_name(file["name"].as_str().unwrap_or(""));
            self.keep(File {
                url: self.url.clone(),
                name: name.unwrap_or_else(|| "download".into()),
                mime: file["mime"].as_str().unwrap_or("").into(),
                bytes: Arc::new(bytes.map_err(|e| e.to_string())?),
            });
        }
        Ok(())
    }
    /// Open what the page has submitted. The name of a field that has to be
    /// filled in first, if that is what stopped it.
    pub fn follow(&mut self, by_hand: bool) -> Result<Followed, String> {
        Ok(match self.submitted(by_hand)? {
            Submitted::Form(request) => self.open(request)?,
            Submitted::Save(request, name) => self.fetch(request, Some(name))?,
            Submitted::Nothing => Followed::Stayed,
            Submitted::Missing(name) => Followed::Missing(name),
        })
    }
    /// Open a page, or keep the file there is in its place.
    pub fn open(&mut self, request: Request) -> Result<Followed, String> {
        self.fetch(request, None)
    }
    /// Open what there is, or save it by this name.
    pub fn fetch(&mut self, request: Request, save: Option<String>) -> Result<Followed, String> {
        let before = (
            std::mem::take(&mut self.url),
            std::mem::take(&mut self.status),
        );
        let (tx, rx) = mpsc::channel();
        let mut options = self.options.clone();
        options.init_scripts = vec![include_str!("layout.js").to_owned()];
        options.init_frames = true;
        if !self.media.is_empty() {
            options.init_scripts.push(self.media_script());
        }
        options.init_scripts.extend(self.scripts.values().cloned());
        options.viewport = Some(self.size);
        options.trace_api = self.trace;
        options.settle = self.settle;
        self.tx
            .send(Job::Load(Box::new(Load {
                request,
                save,
                reply: tx,
                options,
                watch: self.watch.clone(),
                after: self.after.clone(),
            })))
            .map_err(|_| "Tab closed")?;
        match rx.recv().map_err(|_| "Tab closed")?? {
            Landing::Page(url, status) => {
                self.snapshot = None;
                (self.url, self.status) = (url, status);
                Ok(Followed::Opened)
            }
            Landing::File(file) => {
                (self.url, self.status) = before;
                self.keep(file);
                Ok(Followed::Saved)
            }
        }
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
