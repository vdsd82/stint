//! Dedicated workers. Each is a thread of its own with an isolate of its
//! own, and talks to the page that made it through channels: what either
//! one posts is cloned across, as `postMessage` does.
//!
//! A worker's thread runs a small edition of the loader's loop: what the
//! page posted, then the module imports, the fetches and the timers its
//! script asks for, until the worker is quiet. Then it waits for the page,
//! for its next timer, or for the end. [`Pool`] is the page's side of it.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use stint_js::{Engine, EngineOptions, JsError, Watchdog, Watched};
use stint_net::Client;
use stint_webapi::cookies::Cookies;
use stint_webapi::modules::Import;
use stint_webapi::resources::Pending;
use stint_webapi::storage::Storage;
use stint_webapi::structured_clone::Sent;
use stint_webapi::{ConsoleEntry, Level, Realm, RealmError, RealmOptions, TimerRun, World};

use crate::budget::Budget;
use crate::resources::{Downloads, Reply};
use crate::scripts::{Fetcher, Site};

/// How long a worker that has nothing to do waits before it looks again
/// at the page and at the clock.
const IDLE: Duration = Duration::from_millis(25);

/// What a page starts a worker with.
pub(crate) struct Start {
    /// The page's id for the worker, which what it says comes back under.
    pub id: u64,
    /// Where the script is, which is the worker's own address as well.
    pub url: String,
    pub name: String,
    /// Whether the script is a module, which fetches its own imports.
    pub module: bool,
    /// The root script's code, when the page holds it: a blob URL's.
    /// Anything else the thread fetches itself, so that the page's thread
    /// is not held up by it.
    pub code: Option<String>,
    /// What the worker is to say of itself: what its page says.
    pub options: RealmOptions,
    pub budget: Budget,
    /// When the load the worker is part of began: its deadline is the
    /// load's.
    pub started: Instant,
    /// Whether timers run in the worker, which is the load's setting.
    pub timers: bool,
    pub cookies: Option<Arc<dyn Cookies>>,
    /// The page's: its databases and caches.
    pub storage: Storage,
    pub client: Client,
    pub io: tokio::runtime::Handle,
}

/// What a worker tells its page.
pub(crate) enum Said {
    Console(ConsoleEntry),
    /// The worker's script has run, and it has dealt with this many of the
    /// messages its page posted.
    Idle(u64),
    /// A `postMessage` to the page, still serialized.
    Message(Sent),
    /// A script threw, and nothing caught it.
    Uncaught(Uncaught),
    /// The worker's script could not be had, as a browser tells the page.
    Failed,
    /// The worker is done.
    Exited,
}

/// An error no script caught, as the page's `Worker` object hears of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Uncaught {
    /// What the console would say.
    pub text: String,
    pub message: String,
    pub resource: Option<String>,
    pub line: Option<u32>,
    pub column: Option<u32>,
}

/// What a page tells its worker.
pub(crate) enum Told {
    Message(Sent),
    /// The page is done with the worker.
    Stop,
}

/// The most workers of one page that run at once. Any more wait until one is
/// done: each has a thread and an engine of its own.
const AT_ONCE: usize = 16;

/// The workers a page has running, and what they have said.
#[derive(Default)]
pub(crate) struct Pool {
    running: Vec<Spawned>,
    /// How many of them have a thread.
    threads: usize,
    /// Whether any waits for one.
    queued: bool,
}

struct Spawned {
    /// The page's id for the worker.
    id: u64,
    told: Sender<Told>,
    said: Receiver<Said>,
    /// Raised to end the worker. Its thread looks, its waits are short,
    /// and its own watchdog stops whatever script is running.
    stop: Arc<AtomicBool>,
    /// Whether the worker's thread is at something it asked for itself:
    /// a timer, a fetch, an import.
    busy: Arc<AtomicBool>,
    /// Whether an answer is pending: the worker's script has not run yet,
    /// or it has not dealt with all that the page posted to it.
    waiting: bool,
    /// How many messages the page posted to it.
    posted: u64,
    /// The page ended the worker, and whatever it says from then on is
    /// not heard.
    ended: bool,
    /// The worker said it is done, and its thread has been joined.
    done: bool,
    thread: Option<JoinHandle<()>>,
    /// What its thread is to be started with, until there is room for it.
    held: Option<Box<Held>>,
}

/// A worker that has not begun: what it is, what the page posts to it, and
/// where it will say things.
type Held = (Start, Receiver<Told>, Sender<Said>);

impl Pool {
    /// Start a worker's thread, as soon as there is room for one more. What
    /// it says comes back under its id.
    pub fn spawn(&mut self, start: Start) -> u64 {
        let id = start.id;
        let (told, inbox) = std::sync::mpsc::channel();
        let (outbox, said) = std::sync::mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let busy = Arc::new(AtomicBool::new(true));
        self.running.push(Spawned {
            id,
            told,
            said,
            stop,
            busy,
            // Its script has not run yet.
            waiting: true,
            posted: 0,
            ended: false,
            done: false,
            thread: None,
            held: Some(Box::new((start, inbox, outbox))),
        });
        self.queued = true;
        self.begin();
        id
    }

    /// Start those that wait, as far as there is room.
    fn begin(&mut self) {
        if !self.queued || self.threads >= AT_ONCE {
            return;
        }
        for worker in &mut self.running {
            if self.threads >= AT_ONCE {
                return;
            }
            let Some(held) = worker.held.take() else {
                continue;
            };
            self.threads += 1;
            let (stop, busy) = (Arc::clone(&worker.stop), Arc::clone(&worker.busy));
            let thread = std::thread::Builder::new()
                .name(format!("stint-worker-{}", worker.id))
                .spawn(move || {
                    let (start, inbox, outbox) = *held;
                    run(start, inbox, outbox, stop, busy);
                })
                .expect("a worker's thread");
            worker.thread = Some(thread);
        }
        self.queued = false;
    }

    /// Those with a thread.
    fn begun(&self) -> impl Iterator<Item = &Spawned> {
        self.running
            .iter()
            .filter(|worker| !worker.done && worker.held.is_none())
    }

    /// Post a message to a worker. `false` when the page has no such
    /// worker any more.
    pub fn post(&mut self, id: u64, sent: Sent) -> bool {
        let Some(worker) = self.running.iter_mut().find(|worker| worker.id == id) else {
            return false;
        };
        if worker.done || worker.ended || worker.told.send(Told::Message(sent)).is_err() {
            return false;
        }
        // An answer to it is pending until the worker says it has dealt with
        // this one too: what it says of those before may still be on its way.
        worker.posted += 1;
        worker.waiting = true;
        true
    }

    /// End a worker: what it is doing is stopped where it is, and nothing
    /// it says after this is heard.
    pub fn end(&mut self, id: u64) {
        if let Some(worker) = self.running.iter_mut().find(|worker| worker.id == id)
            && !worker.done
        {
            worker.ended = true;
            quiet(worker);
        }
        self.begin();
    }

    /// What the workers have said since they were last asked.
    pub fn heard(&mut self) -> Vec<(u64, Said)> {
        let mut heard = Vec::new();
        for worker in &mut self.running {
            if worker.done {
                continue;
            }
            loop {
                match worker.said.try_recv() {
                    Ok(Said::Exited) | Err(TryRecvError::Disconnected) => {
                        worker.done = true;
                        if let Some(thread) = worker.thread.take() {
                            self.threads -= 1;
                            let _ = thread.join();
                        }
                        break;
                    }
                    Ok(Said::Idle(dealt)) => worker.waiting = dealt < worker.posted,
                    Ok(said) => {
                        if !worker.ended {
                            heard.push((worker.id, said));
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                }
            }
        }
        self.running.retain(|worker| !worker.done);
        self.begin();
        heard
    }

    /// Whether an answer from a worker is pending. A load always waits
    /// for that: it is what the page asked of the worker. One that has not
    /// begun gives none while the others only idle, but does once one that
    /// was ended makes room for it.
    pub fn waiting(&self) -> bool {
        let queued = self.running.iter().any(|worker| worker.held.is_some());
        self.begun()
            .any(|worker| if worker.ended { queued } else { worker.waiting })
    }

    /// Whether a worker is at something it asked for itself, as a page's
    /// timers are left to run for as long as the load settles.
    pub fn active(&self) -> bool {
        self.begun()
            .any(|worker| !worker.ended && worker.busy.load(Ordering::Acquire))
    }

    /// Whether any worker is still at anything.
    pub fn busy(&self) -> bool {
        self.waiting() || self.active()
    }

    /// End every worker, and wait for their threads: the load is over.
    pub fn end_all(&mut self) {
        for worker in &mut self.running {
            worker.ended = true;
            // One that has not begun never will.
            worker.done |= worker.held.take().is_some();
        }
        while self.running.iter().any(|worker| !worker.done) {
            self.heard();
            for worker in &mut self.running {
                if !worker.done {
                    quiet(worker);
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.end_all();
    }
}

/// Tell a worker it is over. Its isolate is not touched from here: the
/// worker's own watchdog, which is on the thread the isolate lives on,
/// stops whatever script is running once it sees the flag.
fn quiet(worker: &mut Spawned) {
    // One that has not begun never will.
    if worker.held.take().is_some() {
        worker.done = true;
        return;
    }
    worker.stop.store(true, Ordering::Release);
    let _ = worker.told.send(Told::Stop);
}

/// The worker's thread: an isolate with a worker's realm, its script, and
/// its loop.
fn run(
    start: Start,
    told: Receiver<Told>,
    said: Sender<Said>,
    stop: Arc<AtomicBool>,
    busy: Arc<AtomicBool>,
) {
    let (started, budget) = (start.started, start.budget);
    let (url, module) = (start.url, start.module);
    let made = Worker::new(Setup {
        url: url.clone(),
        module,
        options: start.options,
        budget,
        started,
        name: start.name,
        cookies: start.cookies,
        storage: start.storage,
        client: &start.client,
        io: &start.io,
        stop: Arc::clone(&stop),
        said: &said,
    });
    let mut worker = match made {
        Ok(worker) => worker,
        Err(why) => {
            let _ = said.send(Said::Uncaught(Uncaught {
                text: format!("Uncaught {why}"),
                message: why.to_string(),
                resource: Some(url),
                line: None,
                column: None,
            }));
            let _ = said.send(Said::Exited);
            return;
        }
    };
    if module {
        worker.module(&url, start.code, None);
    } else {
        match start.code {
            Some(code) => {
                worker.classic(&code);
            }
            None => match worker.fetch(&url, false) {
                Ok(code) => {
                    worker.classic(&code);
                }
                Err(()) => worker.failed(),
            },
        }
    }
    let mut work = Work::new(start.timers);
    // The page is told each time the worker has dealt with all it was
    // given, which is when what the page asked of it is answered, whatever
    // the worker still has pending of its own.
    let mut answered = false;
    let mut dealt = 0;
    let deadline = started.checked_add(budget.timeout);
    loop {
        if worker.ended() {
            break;
        }
        // What the page posted.
        loop {
            match told.try_recv() {
                Ok(Told::Message(sent)) => {
                    worker.hear(&sent);
                    dealt += 1;
                    answered = false;
                }
                Ok(Told::Stop) => stop.store(true, Ordering::Release),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => stop.store(true, Ordering::Release),
            }
        }
        if worker.ended() {
            break;
        }
        let turn = worker.turn(&mut work);
        if matches!(turn, Turn::Spent | Turn::Stopped) {
            break;
        }
        worker.flush();
        if worker.ended() || worker.world(|world| world.worker.closing) {
            break;
        }
        // A timer to come is work of its own too.
        busy.store(!matches!(turn, Turn::Quiet(None)), Ordering::Release);
        if !answered {
            answered = true;
            let _ = said.send(Said::Idle(dealt));
        }
        let next = match turn {
            Turn::Quiet(next) => next,
            Turn::Busy => {
                std::thread::sleep(Duration::from_millis(1));
                continue;
            }
            _ => continue,
        };
        // Nothing to do until the page says something, a timer falls due,
        // or the load is over.
        let wake = match (next, deadline) {
            (Some(due), Some(deadline)) => due.min(deadline),
            (Some(due), None) => due,
            (None, Some(deadline)) => deadline,
            (None, None) => Instant::now() + IDLE,
        };
        match told.recv_timeout(wake.saturating_duration_since(Instant::now())) {
            Ok(Told::Message(sent)) => {
                worker.hear(&sent);
                dealt += 1;
                answered = false;
            }
            Ok(Told::Stop) => break,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    worker.flush();
    // Its page hears of no error, as in a browser. Whoever reads the console
    // does, unless the worker was ended or the load is over anyway.
    if worker.interrupted() && !stop.load(Ordering::Acquire) && started.elapsed() < budget.timeout {
        let why = if worker.engine.out_of_memory() {
            "used more memory than one may".to_owned()
        } else {
            let most = budget.script_time.as_millis();
            format!("ran a script past the {most} ms one may take")
        };
        let _ = said.send(Said::Console(ConsoleEntry {
            level: Level::Error,
            text: format!("Stopped a worker: it {why} ({url})"),
        }));
    }
    let _ = said.send(Said::Exited);
}

/// What a worker's own script keeps it at.
pub(crate) struct Work {
    downloads: Downloads,
    /// Whether timers run at all.
    timers: bool,
    ran: usize,
    imports: usize,
}

impl Work {
    pub fn new(timers: bool) -> Self {
        Self {
            downloads: Downloads::default(),
            timers,
            ran: 0,
            imports: 0,
        }
    }

    /// Count from nothing again, for another load.
    pub fn renew(&mut self) {
        self.downloads.renew();
        self.ran = 0;
        self.imports = 0;
    }
}

/// What came of one look at a worker's own work.
pub(crate) enum Turn {
    /// Some of it was done.
    Went,
    /// It is on its way.
    Busy,
    /// There is none, until the next timer if there is one.
    Quiet(Option<Instant>),
    /// The worker has done all that its budget lets it.
    Spent,
    /// V8 stopped a script.
    Stopped,
}

/// Keep what a fetch said for the loop to pass on.
fn said_along(aside: &Mutex<Vec<(Level, String)>>, said: &mut Vec<(Level, String)>) {
    aside
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .append(said);
}

/// One worker, on its own thread: its isolate and realm, and what it has
/// to say to its page.
pub(crate) struct Worker<'a> {
    /// Ends before the isolate it watches does.
    watchdog: Watchdog,
    engine: Engine,
    realm: Realm,
    watched: Watched,
    said: &'a Sender<Said>,
    /// What the script left to say, in the order it said it, until the
    /// console and the outbox have gone first.
    pending: Vec<Said>,
    client: &'a Client,
    io: &'a tokio::runtime::Handle,
    url: String,
    /// The page that made the worker.
    referrer: String,
    origin: String,
    stop: Arc<AtomicBool>,
    started: Instant,
    budget: Budget,
    /// What `importScripts` had to say, which runs while the world is
    /// borrowed.
    aside: Arc<Mutex<Vec<(Level, String)>>>,
    /// It has used up what one load may use.
    spent: bool,
}

/// What a worker is made with, whichever kind it is.
pub(crate) struct Setup<'a> {
    pub url: String,
    pub module: bool,
    /// What the worker is to say of itself: what its page says.
    pub options: RealmOptions,
    pub budget: Budget,
    pub started: Instant,
    pub name: String,
    pub cookies: Option<Arc<dyn Cookies>>,
    pub storage: Storage,
    pub client: &'a Client,
    pub io: &'a tokio::runtime::Handle,
    pub stop: Arc<AtomicBool>,
    pub said: &'a Sender<Said>,
}

impl<'a> Worker<'a> {
    /// An isolate with a worker's realm, ready for its script.
    pub fn new(setup: Setup<'a>) -> Result<Self, RealmError> {
        let mut options = setup.options;
        options.url = setup.url.clone();
        options.worker = true;
        options.module_worker = setup.module;
        let mut engine = Engine::new(&EngineOptions {
            platform: stint_js::platform::headless_defaults(),
            memory: setup.budget.memory().map(|most| most / 4),
        });
        let realm = Realm::create(&mut engine, &options)?;
        let watched = Watched {
            stop: Arc::clone(&setup.stop),
            ..Watched::default()
        };
        let (budget, started) = (setup.budget, setup.started);
        let watchdog = Watchdog::start(
            engine.stopper(),
            &watched,
            budget.timeout,
            budget.script_time,
            started,
        );
        let origin = realm.with_world(&mut engine, |world| {
            world.window_name = setup.name;
            world.cookies = setup.cookies;
            world.storage = setup.storage;
            world.origin()
        });
        let mut worker = Self {
            watchdog,
            engine,
            realm,
            watched,
            said: setup.said,
            pending: Vec::new(),
            client: setup.client,
            io: setup.io,
            url: setup.url,
            referrer: options.referrer,
            origin,
            stop: setup.stop,
            started,
            budget,
            aside: Arc::default(),
            spent: false,
        };
        worker.connect();
        Ok(worker)
    }

    /// Let the worker's scripts reach the network, by the clock of the load
    /// it is part of now.
    fn connect(&mut self) {
        let (client, io, budget, started) = (
            self.client.clone(),
            self.io.clone(),
            self.budget,
            self.started,
        );
        let (referrer, origin) = (self.referrer.clone(), self.origin.clone());
        let (aside, stop) = (Arc::clone(&self.aside), Arc::clone(&self.stop));
        self.world(|world| {
            crate::loader::configure_network(world, &client, &io, budget, started, None);
            // `importScripts` fetches in place, on this thread. What the
            // fetch has to say is kept aside for the loop, as the world is
            // borrowed meanwhile.
            world.worker.import = Some(Box::new(move |target| {
                let mut fetcher = Fetcher {
                    client: &client,
                    io: &io,
                    budget,
                    elapsed: &|| started.elapsed(),
                    stopped: &|| stop.load(Ordering::Acquire),
                    said: Vec::new(),
                };
                let site = Site {
                    url: &referrer,
                    origin: &origin,
                };
                let code = fetcher.script(target, false, site, None, None);
                said_along(&aside, &mut fetcher.said);
                // The reason has been said for the console.
                code.map_err(|()| String::new())
            }));
        });
    }

    /// Make it a service worker, which `host` answers.
    pub fn become_service(&mut self, host: Box<dyn stint_webapi::service::Scope>) {
        self.realm.serve_worker(&mut self.engine, host);
    }

    /// Dispatch one of a service worker's events.
    pub fn serve(&mut self, id: u64, event: &stint_webapi::service::Event) {
        self.script(|realm, engine| realm.serve(engine, id, event));
    }

    /// The worker is part of another load from here on, which began at
    /// `started`, and may use as much again.
    pub fn lease(&mut self, started: Instant) {
        self.started = started;
        self.spent = false;
        self.connect();
        self.watch();
    }

    fn watch(&mut self) {
        self.watchdog.stop();
        self.watchdog = Watchdog::start(
            self.engine.stopper(),
            &self.watched,
            self.budget.timeout,
            self.budget.script_time,
            self.started,
        );
    }

    /// Whether V8 stopped a script of the worker's.
    pub fn interrupted(&self) -> bool {
        self.watched.interrupted.load(Ordering::Acquire) || self.engine.out_of_memory()
    }

    /// Let scripts run again after V8 stopped one. `false` when the worker
    /// has no memory left to run them in.
    pub fn recover(&mut self) -> bool {
        if self.engine.out_of_memory() {
            return false;
        }
        // Not while the watchdog may still be about to stop one.
        self.watchdog.stop();
        self.engine.cancel_termination();
        self.watched.interrupted.store(false, Ordering::Release);
        self.watch();
        true
    }

    /// Let nothing more run until the next load.
    pub fn exhaust(&mut self) {
        self.spent = true;
    }

    /// Do some of what the worker's script asked for: an import, a fetch, a
    /// timer.
    pub fn turn(&mut self, work: &mut Work) -> Turn {
        let mut went = false;
        // An import a module asked for while running.
        if let Some(request) = self.world(|world| world.modules.pending.pop_front()) {
            work.imports += 1;
            if work.imports > self.budget.max_scripts {
                return Turn::Spent;
            }
            let url = request.url.clone();
            self.module(&url, None, Some(request));
            went = true;
        }
        // What the script asked the network for. A worker is the one frame
        // of its own page here.
        let (url, origin) = (self.url.clone(), self.origin.clone());
        let (budget, client, io) = (self.budget, self.client, self.io);
        let taking = || {
            self.world(|world| world.requests.pop_front())
                .map(|request| (0, request, url.clone(), origin.clone()))
        };
        if !work.downloads.launch(budget, client, io, taking) {
            return Turn::Spent;
        }
        if let Some((_, request, reply)) = work.downloads.poll() {
            self.deliver(request, reply);
            went = true;
        }
        // The timers that fell due.
        if work.timers && work.ran < budget.max_timers {
            match self.timer() {
                TimerRun::Ran => {
                    work.ran += 1;
                    went = true;
                }
                TimerRun::Stopped => return Turn::Stopped,
                TimerRun::None => {}
            }
        }
        let (next, asks) = self.world(|world| {
            (
                world.next_timer(),
                world.requests.len() + world.modules.pending.len(),
            )
        });
        let next = next.filter(|_| work.timers && work.ran < budget.max_timers);
        if went {
            Turn::Went
        } else if asks > 0 || work.downloads.active() {
            Turn::Busy
        } else {
            Turn::Quiet(next)
        }
    }

    pub fn world<R>(&mut self, f: impl FnOnce(&mut World) -> R) -> R {
        self.realm.with_world(&mut self.engine, f)
    }

    /// Scripts are asked for from the page the worker came from.
    fn site(&self) -> Site<'_> {
        Site {
            url: &self.referrer,
            origin: &self.origin,
        }
    }

    /// Fetch a script for the worker, saying on its console why one could
    /// not be had.
    fn fetch(&mut self, url: &str, module: bool) -> Result<String, ()> {
        let fetched = {
            let mut fetcher = Fetcher {
                client: self.client,
                io: self.io,
                budget: self.budget,
                elapsed: &|| self.started.elapsed(),
                stopped: &|| self.ended(),
                said: Vec::new(),
            };
            let code = fetcher.script(url, module, self.site(), None, None);
            (code, std::mem::take(&mut fetcher.said))
        };
        for (level, text) in fetched.1 {
            self.say(level, text);
        }
        fetched.0
    }

    /// Tell the page the script could not be had.
    fn failed(&mut self) {
        let _ = self.said.send(Said::Failed);
    }

    /// Whether nothing more runs: the page is done with the worker, or
    /// the load is.
    pub fn ended(&self) -> bool {
        self.spent
            || self.stop.load(Ordering::Acquire)
            || self.watched.interrupted.load(Ordering::Acquire)
            || self.started.elapsed() >= self.budget.timeout
    }

    /// Run `body` as one script: under the watchdog, with the microtasks
    /// after it. `Err` when V8 stopped it.
    fn under<T>(
        &mut self,
        body: impl FnOnce(&Realm, &mut Engine) -> Result<T, JsError>,
    ) -> Result<T, JsError> {
        self.watched.enter_script();
        let result = body(&self.realm, &mut self.engine);
        if !matches!(&result, Err(error) if error.terminated) {
            self.realm.run_microtasks(&mut self.engine);
        }
        self.watched.leave_script();
        if self.watched.interrupted.load(Ordering::Acquire) || self.engine.out_of_memory() {
            Err(JsError::terminated())
        } else {
            result
        }
    }

    /// Run `body` as a script of the worker's: an error nothing catches
    /// goes to the page. `None` when V8 stopped it, or it threw.
    fn script<T>(
        &mut self,
        body: impl FnOnce(&Realm, &mut Engine) -> Result<T, JsError>,
    ) -> Option<T> {
        match self.under(body) {
            Ok(value) => Some(value),
            Err(error) if error.terminated => None,
            Err(error) => {
                self.uncaught(&error);
                None
            }
        }
    }

    fn uncaught(&mut self, error: &JsError) {
        self.pending.push(Said::Uncaught(Uncaught {
            text: format!("Uncaught {}", error.describe()),
            message: error.message.clone(),
            resource: error.resource.clone(),
            line: error.line,
            column: error.column,
        }));
    }

    fn say(&mut self, level: Level, text: String) {
        self.world(|world| world.log(level, text));
    }

    /// The classic script, fetched or held.
    /// `false` when it threw.
    pub fn classic(&mut self, code: &str) -> bool {
        let url = self.url.clone();
        self.script(|realm, engine| realm.eval(engine, code, &url).map(|_| ()))
            .is_some()
    }

    /// Build the graph with `root` in it and run it, as the loader does
    /// for a page's module: every script fetched, compiled, and linked.
    /// `code` is the root's source when the page holds it, as for a blob
    /// URL. `request` is the dynamic import waiting for `root`, if that
    /// is what asked. `false` when some of the graph could not be had.
    pub fn module(
        &mut self,
        root: &str,
        mut code: Option<String>,
        request: Option<Import>,
    ) -> bool {
        let document = self.realm.options().url.clone();
        let mut stack = vec![root.to_owned()];
        let mut seen = HashSet::new();
        let mut failed = false;
        while let Some(key) = stack.pop() {
            if !seen.insert(key.clone()) {
                continue;
            }
            if self.ended() {
                return false;
            }
            let dependencies = match self.world(|world| world.modules.dependencies(&key)) {
                Some(dependencies) => dependencies,
                None => {
                    if stint_webapi::modules::resolve_url(&document, &document, &key).is_none() {
                        self.say(Level::Error, format!("Unsupported module URL {key}"));
                        failed = true;
                        break;
                    }
                    let held = code.take().filter(|_| key == root);
                    let fetched = match held {
                        Some(code) => Ok(code),
                        None => self.fetch(&key, true),
                    };
                    let Ok(code) = fetched else {
                        failed = true;
                        break;
                    };
                    let compiled = self.under(|realm, engine| {
                        stint_webapi::modules::compile(realm, engine, &key, &document, &code)
                    });
                    match compiled {
                        Ok(dependencies) => dependencies,
                        Err(error) if error.terminated => return false,
                        Err(error) => {
                            self.say(Level::Error, error.describe());
                            failed = true;
                            break;
                        }
                    }
                }
            };
            stack.extend(dependencies.into_iter().rev());
        }
        let run = self.under(|realm, engine| {
            stint_webapi::modules::run(realm, engine, root, request, failed)
        });
        match run {
            Ok(()) => !failed,
            Err(error) if error.terminated => false,
            Err(error) => {
                self.say(Level::Error, error.describe());
                false
            }
        }
    }

    /// What the page posted: a `message` event at the global scope.
    fn hear(&mut self, sent: &Sent) {
        self.script(|realm, engine| realm.deliver_message(engine, sent));
    }

    /// Run the timer that has waited longest, if one is due.
    fn timer(&mut self) -> TimerRun {
        match self.script(
            |realm, engine| match realm.run_due_timer(engine, Instant::now()) {
                TimerRun::Ran => Ok(TimerRun::Ran),
                TimerRun::Stopped => Err(JsError::terminated()),
                TimerRun::None => Ok(TimerRun::None),
            },
        ) {
            Some(run) => run,
            None => TimerRun::Stopped,
        }
    }

    /// The answer to a fetch or an XMLHttpRequest the script made.
    fn deliver(&mut self, request: Pending, mut reply: Reply) {
        if let Some(error) = reply.error.take() {
            self.say(Level::Error, error);
        }
        let delivered = self.under(|realm, engine| {
            realm.deliver(
                engine,
                request,
                reply.status,
                &reply.text,
                &reply.headers,
                reply.opaque,
            )
        });
        if let Err(error) = delivered
            && !error.terminated
        {
            self.say(Level::Uncaught, error.describe());
        }
    }

    /// Hand the page what the worker has said and posted since last asked,
    /// in the order it happened: the console, then messages, then errors
    /// nothing caught.
    pub fn flush(&mut self) {
        let (console, posted) = self.world(|world| {
            (
                world.take_console(),
                std::mem::take(&mut world.worker.outbox),
            )
        });
        let mut console = console;
        console.extend(
            self.aside
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .drain(..)
                .map(|(level, text)| ConsoleEntry { level, text }),
        );
        for entry in console {
            let _ = self.said.send(Said::Console(entry));
        }
        for sent in posted {
            let _ = self.said.send(Said::Message(sent));
        }
        for said in self.pending.drain(..) {
            let _ = self.said.send(said);
        }
    }
}
