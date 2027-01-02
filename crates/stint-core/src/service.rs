//! Service workers. Each has a thread and an isolate of its own, as a
//! dedicated worker has, but belongs to a session and not to a page: it is
//! there for the next page in its scope, with what it holds in memory.
//!
//! [`ServiceWorkers`] is the session's register: which scripts serve which
//! scopes, how far each worker has got, and which pages there are. Pages and
//! workers are on threads of their own and change it under one lock. What a
//! page is to hear of a change waits in its inbox until its loader looks.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use stint_net::{Client, Destination, Request};
use stint_webapi::caches::secure;
use stint_webapi::cookies::Cookies;
use stint_webapi::resources::Call;
use stint_webapi::service::{Answer, Container, Event, Scope};
use stint_webapi::storage::Storage;
use stint_webapi::structured_clone::Sent;
use stint_webapi::{ConsoleEntry, Level, RealmOptions};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::budget::Budget;
use crate::resources::Reply;
use crate::scripts::decode;
use crate::worker::{Said, Turn, Work, Worker};

/// How many registrations a session keeps: each may have an isolate. The
/// one used longest ago makes room for another.
const MAX_REGISTRATIONS: usize = 16;

/// How long a load waits for a worker to install and activate, from when it
/// begins to. One that signs a page's requests is ready well within this. One
/// that puts a whole site in a cache may take minutes, for which no browser
/// holds a page up either; it goes on while the load does, and in the next.
const INSTALL_WAIT: Duration = Duration::from_secs(2);

/// The service workers of a session, for its loads to share: a clone is of
/// the same ones. The workers end with the last clone.
#[derive(Clone, Default)]
pub struct ServiceWorkers(Arc<Owner>);

#[derive(Default)]
struct Owner(Arc<Shared>);

impl Drop for Owner {
    fn drop(&mut self) {
        let threads = {
            let mut state = self.0.lock();
            state.closed = true;
            for worker in state.workers.values() {
                worker.end();
            }
            std::mem::take(&mut state.threads)
        };
        for thread in threads {
            let _ = thread.join();
        }
    }
}

impl std::fmt::Debug for ServiceWorkers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ServiceWorkers(..)")
    }
}
impl PartialEq for ServiceWorkers {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for ServiceWorkers {}

/// The register itself, which pages, workers and requests hold on to
/// without keeping the workers going.
#[derive(Default)]
pub(crate) struct Shared(Mutex<State>);

#[derive(Default)]
struct State {
    next: u64,
    /// In the order they were last used.
    registrations: Vec<Registration>,
    workers: HashMap<u64, Record>,
    clients: HashMap<u64, Page>,
    threads: Vec<JoinHandle<()>>,
    closed: bool,
}

struct Registration {
    id: u64,
    origin: String,
    scope: String,
    installing: Option<u64>,
    waiting: Option<u64>,
    active: Option<u64>,
}

/// How far a worker has got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    /// Its script is on the way, or running for the first time.
    Parsed,
    Installing,
    Installed,
    Activating,
    Activated,
    Redundant,
}

impl Stage {
    fn as_str(self) -> &'static str {
        match self {
            Self::Parsed => "parsed",
            Self::Installing => "installing",
            Self::Installed => "installed",
            Self::Activating => "activating",
            Self::Activated => "activated",
            Self::Redundant => "redundant",
        }
    }
}

struct Record {
    url: String,
    origin: String,
    scope: String,
    module: bool,
    stage: Stage,
    /// When it began to install.
    installing: Instant,
    told: Sender<Told>,
    stop: Arc<AtomicBool>,
    /// Whether it is at something it asked for itself.
    busy: Arc<AtomicBool>,
    /// What pages posted that it has yet to deal with.
    messages: usize,
    skip_waiting: bool,
    /// Its script, for an update to compare.
    code: Arc<str>,
    /// The pages waiting for it to be registered, and their numbers for it.
    jobs: Vec<(u64, u64)>,
    /// The page that last had to do with it, whose console it speaks on.
    page: u64,
}

impl Record {
    fn end(&self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.told.send(Told::Stop);
    }
}

struct Page {
    url: String,
    origin: String,
    frame: bool,
    controller: Option<u64>,
    /// Whether its scripts have asked for `navigator.serviceWorker`.
    open: bool,
    heeds: bool,
    /// Its registrations and updates still to be answered.
    jobs: usize,
    inbox: VecDeque<News>,
    making: Making,
}

/// Something for a page to hear.
pub(crate) enum News {
    Console(ConsoleEntry),
    Event {
        kind: &'static str,
        about: String,
        sent: Option<Sent>,
    },
}

/// What a page has that a worker it registers is made with.
#[derive(Clone)]
pub(crate) struct Making {
    pub options: RealmOptions,
    pub budget: Budget,
    pub started: Instant,
    pub timers: bool,
    pub cookies: Option<Arc<dyn Cookies>>,
    pub storage: Storage,
    pub client: Client,
    pub io: tokio::runtime::Handle,
}

enum Told {
    /// A load has begun, or goes on: the worker may run for as long as it.
    Lease(Instant),
    Event(Event),
    Fetch(Box<Call>, String, UnboundedSender<Answer>),
    Stop,
}

impl Page {
    fn hear(&mut self, kind: &'static str, about: &Value) {
        if self.open {
            self.inbox.push_back(News::Event {
                kind,
                about: about.to_string(),
                sent: None,
            });
        }
    }
}

/// Why a script may not be registered: the name of the error, and what it
/// says.
type Refused = (&'static str, String);

impl State {
    fn id(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    fn worker_json(&self, id: Option<u64>) -> Value {
        id.and_then(|id| Some((id, self.workers.get(&id)?))).map_or(
            Value::Null,
            |(id, worker)| json!({"id": id, "url": worker.url, "state": worker.stage.as_str()}),
        )
    }

    fn registration_json(&self, registration: &Registration) -> Value {
        json!({
            "id": registration.id,
            "scope": registration.scope,
            "installing": self.worker_json(registration.installing),
            "waiting": self.worker_json(registration.waiting),
            "active": self.worker_json(registration.active),
        })
    }

    fn at(&self, id: u64) -> Option<usize> {
        self.registrations.iter().position(|r| r.id == id)
    }

    /// The registration a worker is in.
    fn of_worker(&self, id: u64) -> Option<usize> {
        self.registrations
            .iter()
            .position(|r| [r.installing, r.waiting, r.active].contains(&Some(id)))
    }

    /// The registration a page falls to: that of the longest scope.
    fn matching(&self, origin: &str, url: &str) -> Option<usize> {
        self.registrations
            .iter()
            .enumerate()
            .filter(|(_, r)| r.origin == origin && url.starts_with(&r.scope))
            .max_by_key(|(_, r)| r.scope.len())
            .map(|(at, _)| at)
    }

    /// Tell the pages of an origin how a registration stands.
    fn publish(&mut self, at: usize, found: bool) {
        let mut about = self.registration_json(&self.registrations[at]);
        about["found"] = found.into();
        let origin = self.registrations[at].origin.clone();
        for page in self.clients.values_mut().filter(|p| p.origin == origin) {
            page.hear("registration", &about);
        }
    }

    fn move_to(&mut self, id: u64, stage: Stage) {
        let Some(worker) = self.workers.get_mut(&id) else {
            return;
        };
        worker.stage = stage;
        let origin = worker.origin.clone();
        let about = json!({"id": id, "state": stage.as_str()});
        for page in self.clients.values_mut().filter(|p| p.origin == origin) {
            page.hear("worker", &about);
        }
    }

    /// The worker is of no more use to anyone.
    fn retire(&mut self, id: u64) {
        self.move_to(id, Stage::Redundant);
        if let Some(worker) = self.workers.remove(&id) {
            worker.end();
        }
        for page in self.clients.values_mut() {
            if page.controller == Some(id) {
                page.controller = None;
            }
        }
    }

    fn control(&mut self, client: u64, worker: u64) {
        let about = json!({"worker": self.worker_json(Some(worker))});
        if let Some(page) = self.clients.get_mut(&client) {
            page.controller = Some(worker);
            page.hear("controller", &about);
        }
    }

    /// Settle the promises of the pages that asked for a worker.
    fn answer_jobs(&mut self, jobs: Vec<(u64, u64)>, answer: Result<usize, &Refused>) {
        let registration = answer
            .as_ref()
            .ok()
            .map(|at| self.registration_json(&self.registrations[*at]));
        for (client, job) in jobs {
            let Some(page) = self.clients.get_mut(&client) else {
                continue;
            };
            page.jobs = page.jobs.saturating_sub(1);
            match answer {
                Ok(_) => page.hear(
                    "registered",
                    &json!({"job": job, "registration": registration}),
                ),
                Err((name, message)) => {
                    page.hear(
                        "failed",
                        &json!({"job": job, "name": name, "message": message}),
                    );
                }
            }
        }
    }

    /// Make the waiting worker the active one, if nothing holds it back.
    fn activate(&mut self, at: usize) {
        let Some(next) = self.registrations[at].waiting else {
            return;
        };
        let old = self.registrations[at].active;
        let skips = self.workers.get(&next).is_some_and(|w| w.skip_waiting);
        let in_use = old.is_some()
            && self
                .clients
                .values()
                .any(|page| page.controller.is_some() && page.controller == old);
        if in_use && !skips {
            return;
        }
        self.registrations[at].waiting = None;
        self.registrations[at].active = Some(next);
        self.publish(at, false);
        self.move_to(next, Stage::Activating);
        if let Some(old) = old {
            let served: Vec<u64> = self
                .clients
                .iter()
                .filter(|(_, page)| page.controller == Some(old))
                .map(|(id, _)| *id)
                .collect();
            for client in served {
                self.control(client, next);
            }
            self.retire(old);
        }
        if let Some(worker) = self.workers.get(&next) {
            let _ = worker.told.send(Told::Event(Event::Activate));
        }
    }

    /// Take a registration away. A worker that serves a page goes on
    /// serving it until the page is gone.
    fn remove(&mut self, at: usize) {
        let gone = self.registrations.remove(at);
        let about = json!({"id": gone.id});
        for page in self
            .clients
            .values_mut()
            .filter(|page| page.origin == gone.origin)
        {
            page.hear("unregistered", &about);
        }
        for id in [gone.installing, gone.waiting, gone.active]
            .into_iter()
            .flatten()
        {
            if !self.clients.values().any(|p| p.controller == Some(id)) {
                self.retire(id);
            }
        }
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// A worker's script has run, or could not be had or run. `false` when
    /// the worker is not wanted after all.
    fn evaluated(&self, id: u64, ran: Result<Arc<str>, Refused>) -> bool {
        let mut state = self.lock();
        let Some(worker) = state.workers.get_mut(&id) else {
            return false;
        };
        let jobs = std::mem::take(&mut worker.jobs);
        let (origin, scope) = (worker.origin.clone(), worker.scope.clone());
        let known = state
            .registrations
            .iter()
            .position(|r| r.origin == origin && r.scope == scope);
        let code = match ran {
            Ok(code) => code,
            Err(why) => {
                state.answer_jobs(jobs, Err(&why));
                state.retire(id);
                return false;
            }
        };
        // An update that brought nothing new.
        if let Some(at) = known {
            let r = &state.registrations[at];
            let newest = r.installing.or(r.waiting).or(r.active);
            let same = newest
                .and_then(|id| state.workers.get(&id))
                .is_some_and(|w| w.code == code && w.url == state.workers[&id].url);
            if same {
                state.answer_jobs(jobs, Ok(at));
                state.retire(id);
                return false;
            }
        }
        let at = known.unwrap_or_else(|| {
            if state.registrations.len() >= MAX_REGISTRATIONS {
                let idle = state.registrations.iter().position(|r| {
                    r.active.is_none() || !state.clients.values().any(|p| p.controller == r.active)
                });
                state.remove(idle.unwrap_or(0));
            }
            let registration = state.id();
            state.registrations.push(Registration {
                id: registration,
                origin,
                scope,
                installing: None,
                waiting: None,
                active: None,
            });
            state.registrations.len() - 1
        });
        let before = state.registrations[at].installing.replace(id);
        if let Some(worker) = state.workers.get_mut(&id) {
            worker.code = code;
            worker.stage = Stage::Installing;
            worker.installing = Instant::now();
        }
        state.answer_jobs(jobs, Ok(at));
        if let Some(before) = before {
            state.retire(before);
        }
        // Retiring moves nothing, so the place is still the registration's.
        state.publish(at, true);
        if let Some(worker) = state.workers.get(&id) {
            let _ = worker.told.send(Told::Event(Event::Install));
        }
        true
    }

    /// An event the worker was sent is over.
    fn settled(&self, id: u64, event: &Kind, failure: Option<String>) {
        let mut state = self.lock();
        if let Some(why) = failure
            && *event != Kind::Fetch
        {
            state.say(id, Level::Uncaught, format!("Uncaught (in promise) {why}"));
            if *event == Kind::Install {
                if let Some(at) = state.of_worker(id) {
                    state.registrations[at].installing = None;
                    state.publish(at, false);
                    state.retire(id);
                    let r = &state.registrations[at];
                    if r.waiting.is_none() && r.active.is_none() {
                        state.remove(at);
                    }
                }
                return;
            }
        }
        match event {
            Kind::Install => {
                let Some(at) = state.of_worker(id) else {
                    return;
                };
                state.registrations[at].installing = None;
                let before = state.registrations[at].waiting.replace(id);
                if let Some(before) = before {
                    state.retire(before);
                }
                state.publish(at, false);
                state.move_to(id, Stage::Installed);
                state.activate(at);
            }
            Kind::Activate => state.move_to(id, Stage::Activated),
            Kind::Message => {
                if let Some(worker) = state.workers.get_mut(&id) {
                    worker.messages = worker.messages.saturating_sub(1);
                }
            }
            Kind::Fetch => {}
        }
    }

    /// The worker's thread is over, whatever ended it. A registration does
    /// not outlast its worker: the next page in its scope makes another.
    fn gone(&self, id: u64) {
        let mut state = self.lock();
        if state.closed || !state.workers.contains_key(&id) {
            return;
        }
        state.say(
            id,
            Level::Error,
            "The service worker was stopped".to_owned(),
        );
        let jobs = state
            .workers
            .get_mut(&id)
            .map(|worker| std::mem::take(&mut worker.jobs))
            .unwrap_or_default();
        state.answer_jobs(
            jobs,
            Err(&("AbortError", "The service worker was stopped".to_owned())),
        );
        if let Some(at) = state.of_worker(id) {
            state.remove(at);
        }
        state.retire(id);
    }

    /// Ask the worker that controls the page `client`, if one does, to
    /// answer its request. What it says comes back in order.
    fn ask(&self, client: u64, call: &Call) -> Option<UnboundedReceiver<Answer>> {
        let mut state = self.lock();
        let worker = state.clients.get(&client)?.controller?;
        let worker = state.workers.get_mut(&worker)?;
        worker.page = client;
        let (answer, answered) = unbounded_channel();
        worker
            .told
            .send(Told::Fetch(
                Box::new(call.clone()),
                client.to_string(),
                answer,
            ))
            .ok()?;
        Some(answered)
    }

    /// A page asked for a worker.
    fn register(self: &Arc<Self>, client: u64, job: u64, script: &str, scope: &str, module: bool) {
        let mut state = self.lock();
        let Some(page) = state.clients.get_mut(&client) else {
            return;
        };
        page.jobs += 1;
        let origin = page.origin.clone();
        let jobs = vec![(client, job)];
        if let Err(why) = registrable(&origin, script, scope) {
            state.answer_jobs(jobs, Err(&why));
            return;
        }
        // The same worker, already on its way.
        let coming = state.workers.values_mut().find(|worker| {
            worker.stage == Stage::Parsed
                && (worker.url.as_str(), worker.scope.as_str(), worker.module)
                    == (script, scope, module)
        });
        if let Some(worker) = coming {
            worker.jobs.push((client, job));
            return;
        }
        let known = state
            .registrations
            .iter()
            .position(|r| r.origin == origin && r.scope == scope);
        if let Some(at) = known {
            let r = &state.registrations[at];
            let newest = r.installing.or(r.waiting).or(r.active);
            if newest
                .and_then(|id| state.workers.get(&id))
                .is_some_and(|w| w.url == script && w.module == module)
            {
                state.answer_jobs(jobs, Ok(at));
                return;
            }
        }
        self.start(&mut state, client, jobs, script, scope, module);
    }

    /// Start the thread of a new worker for the page `client`.
    fn start(
        self: &Arc<Self>,
        state: &mut State,
        client: u64,
        jobs: Vec<(u64, u64)>,
        script: &str,
        scope: &str,
        module: bool,
    ) {
        if state.closed {
            return;
        }
        let Some(page) = state.clients.get(&client) else {
            return;
        };
        let (origin, making) = (page.origin.clone(), page.making.clone());
        let id = state.id();
        let (told, inbox) = std::sync::mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let busy = Arc::new(AtomicBool::new(false));
        state.workers.insert(
            id,
            Record {
                url: script.to_owned(),
                origin,
                scope: scope.to_owned(),
                module,
                stage: Stage::Parsed,
                installing: Instant::now(),
                told,
                stop: Arc::clone(&stop),
                busy: Arc::clone(&busy),
                messages: 0,
                skip_waiting: false,
                code: "".into(),
                jobs,
                page: client,
            },
        );
        let start = Start {
            id,
            url: script.to_owned(),
            scope: scope.to_owned(),
            module,
            making,
            stop,
            busy,
            shared: Arc::clone(self),
        };
        let thread = std::thread::Builder::new()
            .name(format!("stint-service-{id}"))
            .spawn(move || run(start, inbox));
        state.threads.retain(|thread| !thread.is_finished());
        match thread {
            Ok(thread) => state.threads.push(thread),
            Err(error) => {
                let jobs = state
                    .workers
                    .remove(&id)
                    .map(|worker| worker.jobs)
                    .unwrap_or_default();
                state.answer_jobs(jobs, Err(&("AbortError", error.to_string())));
            }
        }
    }
}

impl State {
    /// Speak on the console of the page a worker last had to do with.
    fn say(&mut self, worker: u64, level: Level, text: String) {
        let page = self.workers.get(&worker).map(|worker| worker.page);
        if let Some(page) = page.and_then(|page| self.clients.get_mut(&page)) {
            page.inbox
                .push_back(News::Console(ConsoleEntry { level, text }));
        }
    }
}

/// Whether a page of `origin` may register `script` for `scope`.
fn registrable(origin: &str, script: &str, scope: &str) -> Result<(), Refused> {
    let said = "Failed to register a ServiceWorker: ";
    for (what, text) in [("script", script), ("scope", scope)] {
        let url = url::Url::parse(text)
            .ok()
            .filter(|url| matches!(url.scheme(), "http" | "https"))
            .ok_or_else(|| {
                (
                    "TypeError",
                    format!("{said}The URL protocol of the {what} ('{text}') is not supported."),
                )
            })?;
        let path = url.path().to_ascii_lowercase();
        if path.contains("%2f") || path.contains("%5c") {
            return Err((
                "TypeError",
                format!(
                    "{said}The provided {what} ('{text}') includes a disallowed escape character."
                ),
            ));
        }
        if url.origin().ascii_serialization() != origin {
            return Err((
                "SecurityError",
                format!(
                    "{said}The origin of the provided {what} ('{text}') does not match the current origin ('{origin}')."
                ),
            ));
        }
    }
    Ok(())
}

/// The pages of one load, a frame each, among those of its session. They
/// leave with it.
pub(crate) struct Pages {
    shared: Option<Arc<Shared>>,
    ids: HashMap<usize, u64>,
}

impl Drop for Pages {
    fn drop(&mut self) {
        for id in self.ids.values() {
            self.leave(*id);
        }
    }
}

impl Pages {
    pub fn new(workers: Option<&ServiceWorkers>) -> Self {
        Self {
            shared: workers.map(|workers| Arc::clone(&workers.0.0)),
            ids: HashMap::new(),
        }
    }

    pub fn shared(&self) -> Option<Arc<Shared>> {
        self.shared.clone()
    }

    /// A document of this load has come to be at `making.options.url`, in
    /// the frame `frame`. Its id and its side of the workers, unless it may
    /// not use them.
    pub fn enter(&mut self, frame: usize, making: Making) -> Option<(u64, Box<dyn Container>)> {
        if let Some(before) = self.ids.remove(&frame) {
            self.leave(before);
        }
        let shared = self.shared.as_ref()?;
        let mut url = url::Url::parse(&making.options.url).ok()?;
        if !secure(url.as_str()) {
            return None;
        }
        url.set_fragment(None);
        let origin = url.origin().ascii_serialization();
        let mut state = shared.lock();
        let id = state.id();
        let found = state.matching(&origin, url.as_str());
        let controller = found.and_then(|at| state.registrations[at].active);
        if let Some(at) = found {
            // The last used is kept the longest.
            let used = state.registrations.remove(at);
            state.registrations.push(used);
        }
        for worker in state.workers.values_mut().filter(|w| w.origin == origin) {
            let _ = worker.told.send(Told::Lease(making.started));
            worker.page = id;
        }
        state.clients.insert(
            id,
            Page {
                url: url.into(),
                origin,
                frame: frame > 0,
                controller,
                open: false,
                heeds: false,
                jobs: 0,
                inbox: VecDeque::new(),
                making,
            },
        );
        drop(state);
        self.ids.insert(frame, id);
        let side = Side {
            shared: Arc::clone(shared),
            client: id,
        };
        Some((id, Box::new(side)))
    }

    /// A frame has gone, and its document with it.
    pub fn end(&mut self, frame: usize) {
        if let Some(id) = self.ids.remove(&frame) {
            self.leave(id);
        }
    }

    fn leave(&self, id: u64) {
        let Some(shared) = &self.shared else {
            return;
        };
        let mut state = shared.lock();
        let Some(page) = state.clients.remove(&id) else {
            return;
        };
        // A worker that waited for the last page of the one before it to go
        // takes over, and one kept only for this page ends.
        let Some(served) = page.controller else {
            return;
        };
        match state.of_worker(served) {
            Some(at) => state.activate(at),
            None if !state.clients.values().any(|p| p.controller == Some(served)) => {
                state.retire(served);
            }
            None => {}
        }
    }

    /// The load has been given more time, from `started`.
    pub fn lease(&self, started: Instant) {
        let (Some(shared), false) = (&self.shared, self.ids.is_empty()) else {
            return;
        };
        let mut state = shared.lock();
        let mut origins = Vec::new();
        for id in self.ids.values() {
            if let Some(page) = state.clients.get_mut(id) {
                page.making.started = started;
                origins.push(page.origin.clone());
            }
        }
        for worker in state.workers.values() {
            if origins.contains(&worker.origin) {
                let _ = worker.told.send(Told::Lease(started));
            }
        }
    }

    /// What the pages are to hear, and which frame each is for.
    pub fn news(&self) -> Vec<(usize, News)> {
        let (Some(shared), false) = (&self.shared, self.ids.is_empty()) else {
            return Vec::new();
        };
        let mut state = shared.lock();
        let mut news = Vec::new();
        for (frame, id) in &self.ids {
            if let Some(page) = state.clients.get_mut(id) {
                news.extend(page.inbox.drain(..).map(|news| (*frame, news)));
            }
        }
        news
    }

    /// Whether something the pages asked of a worker is still to come, and
    /// whether a worker is at something of its own. Neither, when no page
    /// has a worker.
    pub fn at_work(&self) -> (bool, bool) {
        let (Some(shared), false) = (&self.shared, self.ids.is_empty()) else {
            return (false, false);
        };
        let state = shared.lock();
        let (mut waiting, mut active) = (false, false);
        for page in self.ids.values().filter_map(|id| state.clients.get(id)) {
            waiting |= page.jobs > 0 || !page.inbox.is_empty();
            for worker in state.workers.values().filter(|w| w.origin == page.origin) {
                waiting |= worker.messages > 0
                    || (page.heeds
                        && match worker.stage {
                            Stage::Parsed => true,
                            Stage::Installing | Stage::Activating => {
                                worker.installing.elapsed() < INSTALL_WAIT
                            }
                            _ => false,
                        });
                active |= worker.busy.load(Ordering::Acquire);
            }
        }
        (waiting, active)
    }
}

/// A page's side of the workers.
struct Side {
    shared: Arc<Shared>,
    client: u64,
}

impl Container for Side {
    fn open(&mut self) -> String {
        let mut state = self.shared.lock();
        let Some(page) = state.clients.get_mut(&self.client) else {
            return json!({"registrations": [], "controller": null}).to_string();
        };
        page.open = true;
        let (origin, controller) = (page.origin.clone(), page.controller);
        let registrations: Vec<Value> = state
            .registrations
            .iter()
            .filter(|r| r.origin == origin)
            .map(|r| state.registration_json(r))
            .collect();
        json!({"registrations": registrations, "controller": state.worker_json(controller)})
            .to_string()
    }

    fn register(&mut self, job: u64, script: &str, scope: &str, module: bool) {
        self.shared
            .register(self.client, job, script, scope, module);
    }

    fn update(&mut self, job: u64, registration: u64) {
        let mut state = self.shared.lock();
        let Some(page) = state.clients.get_mut(&self.client) else {
            return;
        };
        page.jobs += 1;
        let jobs = vec![(self.client, job)];
        let newest = state.at(registration).and_then(|at| {
            let r = &state.registrations[at];
            let newest = r.installing.or(r.waiting).or(r.active)?;
            let worker = state.workers.get(&newest)?;
            Some((worker.url.clone(), worker.scope.clone(), worker.module))
        });
        match newest {
            Some((script, scope, module)) => {
                self.shared
                    .start(&mut state, self.client, jobs, &script, &scope, module);
            }
            None => state.answer_jobs(
                jobs,
                Err(&(
                    "TypeError",
                    "Failed to update a ServiceWorker: it is no longer registered.".to_owned(),
                )),
            ),
        }
    }

    fn unregister(&mut self, registration: u64) -> bool {
        let mut state = self.shared.lock();
        let at = state.at(registration);
        if let Some(at) = at {
            state.remove(at);
        }
        at.is_some()
    }

    fn post(&mut self, worker: u64, sent: Sent) {
        let mut state = self.shared.lock();
        let Some(client) = client_json(&state, self.client, None) else {
            return;
        };
        let origin = state.clients[&self.client].origin.clone();
        if let Some(worker) = state.workers.get_mut(&worker) {
            worker.page = self.client;
            let event = Event::Message {
                sent,
                origin,
                client: client.to_string(),
            };
            if worker.told.send(Told::Event(event)).is_ok() {
                worker.messages += 1;
            }
        }
    }

    fn heed(&mut self) {
        if let Some(page) = self.shared.lock().clients.get_mut(&self.client) {
            page.heeds = true;
        }
    }
}

/// A page as a service worker sees it.
fn client_json(state: &State, id: u64, worker: Option<u64>) -> Option<Value> {
    let page = state.clients.get(&id)?;
    Some(json!({
        "id": id.to_string(),
        "url": page.url,
        "frame": page.frame,
        "controlled": worker.is_some() && page.controller == worker,
    }))
}

/// Send a page's request: to the service worker that controls the page, if
/// one does, and to the network if the worker leaves it that.
pub(crate) async fn send(
    workers: Option<&Shared>,
    client: &Client,
    outside: Option<&Client>,
    call: Call,
    site: crate::scripts::Site<'_>,
    limit: usize,
    events: Option<(usize, &crate::resources::Sender, bool)>,
) -> Result<Reply, String> {
    let asked = workers
        .zip(call.client)
        .and_then(|(workers, client)| workers.ask(client, &call));
    if let Some(mut answers) = asked {
        // A worker that ends without a word is a network error.
        match answers.recv().await {
            Some(Answer::Pass) => {}
            Some(Answer::Head(head)) => return answered(head, answers, call, limit, events).await,
            Some(Answer::Failed(why)) => return Err(why),
            _ => return Err(String::new()),
        }
    }
    crate::cors::send(client, outside, call, site.url, site.origin, limit, events).await
}

/// Pass on a response that comes from a service worker, as one from the
/// network is passed on.
async fn answered(
    head: stint_webapi::service::Head,
    mut answers: UnboundedReceiver<Answer>,
    call: Call,
    limit: usize,
    events: Option<(usize, &crate::resources::Sender, bool)>,
) -> Result<Reply, String> {
    let status = head.status;
    let mut reply = Reply {
        status,
        opaque: head.opaque,
        url: if head.url.is_empty() {
            call.url
        } else {
            head.url
        },
        redirected: head.redirected,
        foreign: head.foreign,
        mime: head
            .headers
            .iter()
            .find(|(name, _)| name == "content-type")
            .and_then(|(_, value)| value.split(';').next())
            .map(|mime| mime.trim().to_ascii_lowercase())
            .unwrap_or_default(),
        headers: head.headers,
        ..Reply::default()
    };
    if reply.opaque {
        if call.redirect == "manual" && call.mode != stint_webapi::resources::Mode::NoCors {
            reply.stage = "manual";
        }
        return Ok(reply);
    }
    let events =
        events.filter(|_| !call.xhr && call.method != "HEAD" && !matches!(status, 204 | 205 | 304));
    if let Some((id, sender, _)) = events {
        let head = Reply {
            status,
            stage: "headers",
            url: reply.url.clone(),
            headers: reply.headers.clone(),
            foreign: reply.foreign,
            redirected: reply.redirected,
            ..Reply::default()
        };
        sender.send((id, head)).await.map_err(|_| String::new())?;
    }
    let (mut size, mut bytes) = (0, Vec::new());
    loop {
        match answers.recv().await {
            Some(Answer::Chunk(chunk)) => {
                size += chunk.len();
                if size > limit {
                    return Err(String::new());
                }
                match events {
                    Some((id, sender, trace)) => {
                        if trace {
                            bytes.extend_from_slice(&chunk);
                        }
                        if chunk.is_empty() {
                            continue;
                        }
                        let part = Reply {
                            status,
                            stage: "chunk",
                            bytes: chunk,
                            ..Reply::default()
                        };
                        sender.send((id, part)).await.map_err(|_| String::new())?;
                    }
                    None => bytes.extend_from_slice(&chunk),
                }
            }
            Some(Answer::End) => break,
            Some(Answer::Failed(why)) => return Err(why),
            _ => return Err(String::new()),
        }
    }
    if events.is_some() {
        reply.stage = "end";
    }
    if call.image {
        reply.bytes = bytes;
    } else {
        reply.text = decode(&bytes);
    }
    Ok(reply)
}

struct Start {
    id: u64,
    url: String,
    scope: String,
    module: bool,
    making: Making,
    stop: Arc<AtomicBool>,
    busy: Arc<AtomicBool>,
    shared: Arc<Shared>,
}

/// The kind of an event a worker is at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Install,
    Activate,
    Message,
    Fetch,
}

/// The events a worker is at, by the id its scope knows them under.
type Pending = Arc<Mutex<HashMap<u64, Doing>>>;

struct Doing {
    kind: Kind,
    /// Who waits for the answer to a fetch, until all of it is given.
    taker: Option<UnboundedSender<Answer>>,
    /// The event is over, though its answer may still be on its way.
    settled: bool,
}

/// A worker's side of the register.
struct Host {
    id: u64,
    shared: Arc<Shared>,
    pending: Pending,
}

fn locked<T>(kept: &Mutex<T>) -> MutexGuard<'_, T> {
    kept.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Scope for Host {
    fn answer(&mut self, id: u64, answer: Answer) -> bool {
        let mut pending = locked(&self.pending);
        let Some(doing) = pending.get_mut(&id) else {
            return false;
        };
        let last = !matches!(answer, Answer::Head(_) | Answer::Chunk(_));
        let taken = doing
            .taker
            .as_ref()
            .is_some_and(|taker| taker.send(answer).is_ok());
        if last || !taken {
            doing.taker = None;
            if doing.settled {
                pending.remove(&id);
            }
        }
        taken
    }

    fn settled(&mut self, id: u64, failure: Option<String>) {
        let kind = {
            let mut pending = locked(&self.pending);
            let Some(doing) = pending.get_mut(&id) else {
                return;
            };
            doing.settled = true;
            let kind = doing.kind;
            if doing.taker.is_none() {
                pending.remove(&id);
            }
            kind
        };
        self.shared.settled(self.id, &kind, failure);
    }

    fn skip_waiting(&mut self) {
        let mut state = self.shared.lock();
        let Some(worker) = state.workers.get_mut(&self.id) else {
            return;
        };
        worker.skip_waiting = true;
        if worker.stage == Stage::Installed
            && let Some(at) = state.of_worker(self.id)
        {
            state.activate(at);
        }
    }

    fn claim(&mut self) -> bool {
        let mut state = self.shared.lock();
        let Some(at) = state.of_worker(self.id) else {
            return false;
        };
        if state.registrations[at].active != Some(self.id) {
            return false;
        }
        let mine = state.registrations[at].id;
        let claimed: Vec<u64> = state
            .clients
            .iter()
            .filter(|(_, page)| {
                page.controller != Some(self.id)
                    && state
                        .matching(&page.origin, &page.url)
                        .is_some_and(|at| state.registrations[at].id == mine)
            })
            .map(|(id, _)| *id)
            .collect();
        for client in claimed {
            state.control(client, self.id);
        }
        true
    }

    fn clients(&mut self) -> String {
        let state = self.shared.lock();
        let Some(origin) = state.workers.get(&self.id).map(|w| w.origin.as_str()) else {
            return "[]".to_owned();
        };
        let mut ids: Vec<u64> = state
            .clients
            .iter()
            .filter(|(_, page)| page.origin == origin)
            .map(|(id, _)| *id)
            .collect();
        ids.sort_unstable();
        let clients: Vec<Value> = ids
            .into_iter()
            .filter_map(|id| client_json(&state, id, Some(self.id)))
            .collect();
        Value::from(clients).to_string()
    }

    fn post(&mut self, client: &str, sent: Sent) {
        let mut state = self.shared.lock();
        let worker = state.worker_json(Some(self.id));
        let origin = state.workers.get(&self.id).map(|w| w.origin.clone());
        let page = client
            .parse()
            .ok()
            .and_then(|id: u64| state.clients.get_mut(&id));
        if let (Some(page), Some(origin)) = (page, origin)
            && page.origin == origin
            && page.open
        {
            page.inbox.push_back(News::Event {
                kind: "message",
                about: json!({"worker": worker, "origin": origin}).to_string(),
                sent: Some(sent),
            });
        }
    }

    fn state(&mut self) -> String {
        let state = self.shared.lock();
        let registration = state
            .of_worker(self.id)
            .map(|at| state.registration_json(&state.registrations[at]))
            .or_else(|| {
                // It is not in it yet while its script first runs.
                let scope = &state.workers.get(&self.id)?.scope;
                Some(json!({"scope": scope}))
            });
        json!({"worker": state.worker_json(Some(self.id)), "registration": registration})
            .to_string()
    }

    fn unregister(&mut self) -> bool {
        let mut state = self.shared.lock();
        let at = state.of_worker(self.id);
        if let Some(at) = at {
            state.remove(at);
        }
        at.is_some()
    }
}

/// Fetch a service worker's script, and check that it may have its scope.
fn script(start: &Start, stopped: &dyn Fn() -> bool) -> Result<String, Refused> {
    let making = &start.making;
    let said = format!(
        "Failed to register a ServiceWorker for scope ('{}') with script ('{}'): ",
        start.scope, start.url
    );
    let failed = |why: &str| ("TypeError", format!("{said}{why}"));
    let request = Request::new(&start.url, Destination::Script)
        .with_referrer(&making.options.referrer)
        .with_header("Service-Worker", "script")
        .with_header("sec-fetch-dest", "serviceworker")
        .with_header("sec-fetch-mode", "same-origin");
    let fetched = making.io.block_on(async {
        let whole = async {
            let response = making
                .client
                .send(&request)
                .await
                .map_err(|_| failed("An unknown error occurred when fetching the script."))?;
            if !response.is_ok() {
                return Err(failed(&format!(
                    "A bad HTTP response code ({}) was received when fetching the script.",
                    response.status()
                )));
            }
            if response.url() != start.url {
                return Err(failed(
                    "The script resource is behind a redirect, which is disallowed.",
                ));
            }
            if !response
                .mime()
                .is_some_and(stint_webapi::world::is_script_type)
            {
                return Err((
                    "SecurityError",
                    format!(
                        "{said}The script has an unsupported MIME type ('{}').",
                        response.mime().unwrap_or_default()
                    ),
                ));
            }
            within(start, response.header("service-worker-allowed"))
                .map_err(|why| ("SecurityError", format!("{said}{why}")))?;
            response
                .bytes(Some(making.budget.max_bytes))
                .await
                .map(|bytes| decode(&bytes))
                .map_err(|_| failed("An unknown error occurred when fetching the script."))
        };
        let given_up = async {
            while !stopped() {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        };
        tokio::select! {
            whole = whole => Some(whole),
            () = given_up => None,
        }
    });
    fetched.unwrap_or_else(|| Err(failed("The load ended before the script had come.")))
}

/// Whether the worker's scope is under the directory of its script, or the
/// one its server allows it instead.
fn within(start: &Start, allowed: Option<&str>) -> Result<(), String> {
    let wrong = || "The scope or the script is not a URL.".to_owned();
    let script = url::Url::parse(&start.url).map_err(|_| wrong())?;
    let scope = url::Url::parse(&start.scope).map_err(|_| wrong())?;
    let widest = script.join(allowed.unwrap_or("./")).map_err(|_| wrong())?;
    if widest.origin() == scope.origin() && scope.path().starts_with(widest.path()) {
        return Ok(());
    }
    Err(format!(
        "The path of the provided scope ('{}') is not under the max scope allowed ('{}'). Adjust the scope, move the Service Worker script, or use the Service-Worker-Allowed HTTP header to allow the scope.",
        scope.path(),
        widest.path()
    ))
}

/// The worker's thread.
fn run(start: Start, told: Receiver<Told>) {
    let (id, shared) = (start.id, Arc::clone(&start.shared));
    let (said, hears) = std::sync::mpsc::channel();
    serve(&start, &told, &said, &hears);
    shared.gone(id);
}

fn serve(start: &Start, told: &Receiver<Told>, said: &Sender<Said>, hears: &Receiver<Said>) {
    let making = &start.making;
    let budget = making.budget;
    let mut options = making.options.clone();
    options.referrer = options.url.clone();
    options.inherited = None;
    let refused = |why: String| {
        start.shared.evaluated(start.id, Err(("TypeError", why)));
    };
    let made = Worker::new(crate::worker::Setup {
        url: start.url.clone(),
        module: start.module,
        options,
        budget,
        started: making.started,
        name: String::new(),
        cookies: making.cookies.clone(),
        storage: making.storage.clone(),
        client: &making.client,
        io: &making.io,
        stop: Arc::clone(&start.stop),
        said,
    });
    let mut worker = match made {
        Ok(worker) => worker,
        Err(why) => return refused(why.to_string()),
    };
    let pending = Pending::default();
    let host = Host {
        id: start.id,
        shared: Arc::clone(&start.shared),
        pending: Arc::clone(&pending),
    };
    worker.become_service(Box::new(host));

    // The script itself. Its errors are the console's, and the page's.
    let code = match script(start, &|| worker.ended()) {
        Ok(code) => code,
        Err(why) => {
            start.shared.evaluated(start.id, Err(why));
            return;
        }
    };
    let ran = if start.module {
        worker.module(&start.url, Some(code.clone()), None)
    } else {
        worker.classic(&code)
    };
    worker.flush();
    pass_on(start, hears);
    if !ran {
        return refused(format!(
            "Failed to register a ServiceWorker for scope ('{}') with script ('{}'): ServiceWorker script evaluation failed",
            start.scope, start.url
        ));
    }
    if !start.shared.evaluated(start.id, Ok(code.into())) {
        return;
    }

    let mut work = Work::new(making.timers);
    let mut started = making.started;
    // The events to come, and those of pages that wait for it to be active.
    let mut events: VecDeque<Told> = VecDeque::new();
    let mut count = 0;
    loop {
        loop {
            match told.try_recv() {
                Ok(Told::Lease(since)) => {
                    if since > started {
                        started = since;
                        worker.lease(started);
                        work.renew();
                    }
                }
                Ok(Told::Stop) => return,
                Ok(event) => events.push_back(event),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }
        if start.stop.load(Ordering::Acquire) {
            return;
        }
        if worker.interrupted() {
            // What it was at is over, and nobody is to wait for it. The
            // worker itself goes on, unless it has used up its memory.
            worker.flush();
            pass_on(start, hears);
            let over: Vec<Doing> = locked(&pending).drain().map(|(_, doing)| doing).collect();
            for doing in over.into_iter().filter(|doing| !doing.settled) {
                let failure = (doing.kind == Kind::Install)
                    .then(|| "The service worker ran for longer than it may".to_owned());
                start.shared.settled(start.id, &doing.kind, failure);
            }
            if !worker.recover() {
                return;
            }
        }
        if worker.ended() {
            // The load is over, and the worker rests until there is another.
            // A request that came too late is not kept waiting for that.
            start.busy.store(false, Ordering::Release);
            events.retain(|event| !matches!(event, Told::Fetch(..)));
            match told.recv() {
                Ok(Told::Lease(since)) => {
                    if since > started {
                        started = since;
                        worker.lease(started);
                        work.renew();
                    }
                }
                Ok(Told::Stop) | Err(_) => return,
                Ok(event) => events.push_back(event),
            }
            continue;
        }
        let next = events.iter().position(|event| {
            !matches!(event, Told::Fetch(..)) || !start.shared.activating(start.id)
        });
        let mut went = false;
        if let Some(event) = next.and_then(|at| events.remove(at)) {
            count += 1;
            let (kind, event, taker) = match event {
                Told::Fetch(call, client, taker) => {
                    (Kind::Fetch, Event::Fetch { call, client }, Some(taker))
                }
                Told::Event(event) => (
                    match event {
                        Event::Install => Kind::Install,
                        Event::Activate => Kind::Activate,
                        _ => Kind::Message,
                    },
                    event,
                    None,
                ),
                Told::Lease(_) | Told::Stop => unreachable!("dealt with above"),
            };
            let doing = Doing {
                kind,
                taker,
                settled: false,
            };
            locked(&pending).insert(count, doing);
            worker.serve(count, &event);
            went = true;
        }
        let turn = worker.turn(&mut work);
        worker.flush();
        pass_on(start, hears);
        let next = match turn {
            Turn::Spent => {
                // It has done all it may in one load.
                worker.exhaust();
                continue;
            }
            Turn::Busy => {
                start.busy.store(true, Ordering::Release);
                std::thread::sleep(Duration::from_millis(1));
                continue;
            }
            Turn::Went => {
                start.busy.store(true, Ordering::Release);
                continue;
            }
            Turn::Stopped => continue,
            Turn::Quiet(next) => next,
        };
        if went || !events.is_empty() {
            continue;
        }
        start.busy.store(next.is_some(), Ordering::Release);
        let deadline = started + budget.timeout;
        let wake = next.map_or(deadline, |next| next.min(deadline));
        match told.recv_timeout(wake.saturating_duration_since(Instant::now())) {
            Ok(Told::Lease(since)) => {
                if since > started {
                    started = since;
                    worker.lease(started);
                    work.renew();
                }
            }
            Ok(Told::Stop) | Err(RecvTimeoutError::Disconnected) => return,
            Ok(event) => events.push_back(event),
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

impl Shared {
    fn activating(&self, id: u64) -> bool {
        self.lock()
            .workers
            .get(&id)
            .is_some_and(|worker| worker.stage == Stage::Activating)
    }
}

/// Say on a page's console what the worker said on its own.
fn pass_on(start: &Start, hears: &Receiver<Said>) {
    for said in hears.try_iter() {
        let entry = match said {
            Said::Console(entry) => entry,
            Said::Uncaught(error) => ConsoleEntry {
                level: Level::Uncaught,
                text: error.text,
            },
            _ => continue,
        };
        start.shared.lock().say(start.id, entry.level, entry.text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The worker of a page on the internet may not look into the network
    /// Stint is on, no more than the page may.
    #[test]
    fn a_worker_cannot_reach_into_the_local_network() {
        let io = tokio::runtime::Runtime::new().expect("a runtime");
        let (said, hears) = std::sync::mpsc::channel();
        let client = Client::new(Default::default(), &Default::default()).expect("a client");
        let mut worker = Worker::new(crate::worker::Setup {
            url: "https://shop.test/sw.js".into(),
            module: false,
            options: RealmOptions::new("https://shop.test/"),
            budget: Budget::default(),
            started: Instant::now(),
            name: String::new(),
            cookies: None,
            storage: Storage::default(),
            client: &client,
            io: io.handle(),
            stop: Arc::default(),
            said: &said,
        })
        .expect("a worker");
        worker.become_service(Box::new(Host {
            id: 1,
            shared: Arc::default(),
            pending: Pending::default(),
        }));
        assert!(worker.classic(
            "(async () => {
  for (const at of ['127.0.0.1', 'localhost', '[::1]', '10.0.0.1', '192.168.1.1', '169.254.169.254', 'nas.local']) {
    const url = `https://${at}:1/`;
    for (const ask of [() => fetch(url), () => fetch(url, {mode: 'no-cors'}),
      () => caches.open('one').then(cache => cache.add(url))])
      console.log(await ask().then(() => 'reached ' + at, error => error.message));
  }
})();"
        ));
        let mut work = Work::new(true);
        while !matches!(worker.turn(&mut work), Turn::Quiet(_)) {}
        worker.flush();
        let lines: Vec<String> = hears
            .try_iter()
            .filter_map(|said| match said {
                Said::Console(entry) => Some(entry.text),
                _ => None,
            })
            .collect();
        assert_eq!(
            lines,
            ["A page cannot reach further into the local network than it is"; 21]
        );
    }

    #[test]
    fn a_script_and_its_scope_are_of_the_pages_origin() {
        let origin = "https://shop.test";
        let ask = |script, scope| {
            registrable(origin, script, scope)
                .map_err(|(name, _)| name)
                .err()
        };
        assert_eq!(ask("https://shop.test/sw.js", "https://shop.test/"), None);
        for (script, scope, name) in [
            (
                "https://cdn.test/sw.js",
                "https://shop.test/",
                "SecurityError",
            ),
            (
                "https://shop.test/sw.js",
                "https://cdn.test/",
                "SecurityError",
            ),
            (
                "http://shop.test/sw.js",
                "https://shop.test/",
                "SecurityError",
            ),
            (
                "blob:https://shop.test/1",
                "https://shop.test/",
                "TypeError",
            ),
            (
                "https://shop.test/a%2Fsw.js",
                "https://shop.test/",
                "TypeError",
            ),
        ] {
            assert_eq!(ask(script, scope), Some(name), "{script} {scope}");
        }
    }
}
