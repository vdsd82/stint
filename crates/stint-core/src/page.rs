//! A page while it loads: its realm, and the watchdog that keeps a script
//! from running past its time.
//!
//! V8 runs on one thread. The watchdog is another one, which stops the
//! isolate when the script running has taken longer than the budget
//! allows, or when the load as a whole is out of time. It keeps watching
//! until the page is done, because the script after one that was stopped
//! would run away just the same.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use stint_dom::Document;
use stint_js::{Engine, EngineOptions, JsError, JsValue};
use stint_net::{Identity, Platform};
use stint_webapi::{
    ConsoleEntry, Interface, Level, Realm, RealmError, RealmOptions, Target, TimerRun, World,
};

use crate::budget::Budget;
use stint_webapi::evaluation::Evaluation;

/// How often the watchdog looks at the clock.
const TICK: Duration = Duration::from_millis(2);

pub(crate) struct Page {
    engine: Engine,
    realm: Realm,
    budget: Budget,
    started: Instant,
    /// When the script running now began, in milliseconds since the
    /// process started; zero while no script runs. The watchdog reads it.
    script_started: Arc<AtomicU64>,
    interrupted: Arc<AtomicBool>,
    watchdog: Option<(Arc<AtomicBool>, JoinHandle<()>)>,
    /// How many scripts began to run, the ones cut off included.
    pub scripts: usize,
    pub preload: Option<crate::scripts::Preload>,
}

impl Drop for Page {
    fn drop(&mut self) {
        self.stop_watchdog();
    }
}

impl Page {
    /// A page at `url`, saying `identity` is looking at it.
    pub fn new(
        url: &str,
        identity: &Identity,
        budget: Budget,
        started: Instant,
    ) -> Result<Self, RealmError> {
        let mut options = RealmOptions::new(url);
        options.user_agent = identity.user_agent().into_owned();
        options.platform = platform_of(identity.platform).to_owned();
        let languages: Vec<String> = identity
            .accept_language
            .split(',')
            .filter_map(|tag| tag.split(';').next())
            .map(|tag| tag.trim().to_owned())
            .filter(|tag| !tag.is_empty())
            .collect();
        if !languages.is_empty() {
            options.language = languages[0].clone();
            options.languages = languages;
        }
        let mut engine = Engine::new(&EngineOptions {
            platform: stint_js::platform::headless_defaults(),
            ..Default::default()
        });
        let realm = Realm::create(&mut engine, &options)?;
        Ok(Self {
            engine,
            realm,
            budget,
            started,
            interrupted: Arc::new(AtomicBool::new(false)),
            script_started: Arc::new(AtomicU64::new(0)),
            watchdog: None,
            scripts: 0,
            preload: None,
        })
    }

    pub fn budget(&self) -> Budget {
        self.budget
    }

    /// How long the load has been going on.
    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    /// The document's address, as `document.URL` reports it.
    pub fn url(&mut self) -> String {
        self.world(|world| world.url.clone())
    }

    pub fn world<R>(&mut self, f: impl FnOnce(&mut World) -> R) -> R {
        self.realm.with_world(&mut self.engine, f)
    }

    /// Run a script. The watchdog counts its time against the budget.
    pub fn eval(&mut self, source: &str, name: &str) -> Result<JsValue, JsError> {
        self.enter_script();
        let result = self.realm.eval(&mut self.engine, source, name);
        self.finish_task(result)
    }

    pub fn compile_module(
        &mut self,
        key: &str,
        base: &str,
        code: &str,
    ) -> Result<Vec<String>, JsError> {
        self.enter_script();
        let result = stint_webapi::modules::compile(&self.realm, &mut self.engine, key, base, code);
        self.finish_task(result)
    }

    pub fn run_module(
        &mut self,
        key: &str,
        request: Option<stint_webapi::modules::Import>,
        failed: bool,
    ) -> Result<(), JsError> {
        self.enter_script();
        let result =
            stint_webapi::modules::run(&self.realm, &mut self.engine, key, request, failed);
        self.finish_task(result)
    }

    pub fn describe(&mut self, id: &str) -> Option<(stint_dom::NodeKey, u8, String)> {
        stint_webapi::evaluation::describe(&self.realm, &mut self.engine, id)
    }
    pub fn resolve(&mut self, key: stint_dom::NodeKey, id: &str) -> Option<()> {
        stint_webapi::evaluation::resolve(&self.realm, &mut self.engine, key, id)
    }
    pub fn begin_evaluation(
        &mut self,
        source: &str,
        arguments: Option<&[String]>,
        wait: bool,
    ) -> Result<Evaluation, JsError> {
        self.enter_script();
        let result = Evaluation::start(&self.realm, &mut self.engine, source, arguments, wait);
        self.finish_task(result)
    }
    pub fn expose_version(&mut self) {
        self.realm.expose_version(&mut self.engine);
    }
    pub fn pending(&mut self, result: &Evaluation) -> bool {
        result.pending(&self.realm, &mut self.engine)
    }
    pub fn finish_evaluation(
        &mut self,
        result: Evaluation,
        wait: bool,
        by_value: bool,
        retain: Option<&str>,
    ) -> Result<JsValue, JsError> {
        self.enter_script();
        let result = result.finish(&self.realm, &mut self.engine, wait, by_value, retain);
        self.finish_task(result)
    }

    // Keep the watchdog armed through the checkpoint. V8 can consume a
    // termination inside a promise callback without returning an error.
    fn finish_task<T>(&mut self, result: Result<T, JsError>) -> Result<T, JsError> {
        if !matches!(&result, Err(error) if error.terminated) {
            self.realm.run_microtasks(&mut self.engine);
        }
        self.leave_script();
        if self.interrupted.load(Ordering::Acquire) || self.engine.out_of_memory() {
            Err(JsError::terminated())
        } else {
            result
        }
    }

    /// Fire an event the engine itself makes. `Ok(false)` when a listener
    /// cancelled it; `Err` when V8 stopped a listener, which the isolate
    /// does not remember by itself.
    pub fn fire(&mut self, target: Target, kind: &str, bubbles: bool) -> Result<bool, JsError> {
        self.enter_script();
        let fired = self.realm.fire(
            &mut self.engine,
            target,
            Interface::Event,
            kind,
            bubbles,
            false,
        );
        self.finish_task(fired)
    }

    /// Run the timers due now, oldest first, at most `max` of them. Each
    /// counts against the script time like any script. Returns how many
    /// ran, and whether V8 stopped one.
    pub fn due_timers(&mut self, max: usize) -> (usize, bool) {
        let mut ran = 0;
        while ran < max && self.elapsed() < self.budget.timeout {
            self.enter_script();
            let run = self.realm.run_due_timer(&mut self.engine, Instant::now());
            match run {
                TimerRun::Ran => {
                    ran += 1;
                    if self.finish_task(Ok(())).is_err() {
                        return (ran, true);
                    }
                }
                TimerRun::Stopped => {
                    self.leave_script();
                    return (ran + 1, true);
                }
                TimerRun::None => {
                    self.leave_script();
                    break;
                }
            }
        }
        (ran, false)
    }

    pub fn deliver(
        &mut self,
        request: stint_webapi::resources::Pending,
        reply: crate::resources::Reply,
    ) -> Result<(), JsError> {
        self.enter_script();
        let result = self.realm.deliver(
            &mut self.engine,
            request,
            reply.status,
            &reply.text,
            &reply.headers,
            reply.opaque,
        );
        self.finish_task(result)
    }

    pub fn log(&mut self, level: Level, text: impl Into<String>) {
        let text = text.into();
        self.world(|world| world.log(level, text));
    }

    /// How many timers the page has pending, animation frames included.
    pub fn pending_timers(&mut self) -> usize {
        self.world(|world| world.pending_timers())
    }

    /// Whether V8 is refusing to run JavaScript right now. A stop is
    /// reported by the call it stopped, and V8 forgets it as soon as the
    /// exception is delivered, so this is only ever a safety net.
    pub fn terminating(&self) -> bool {
        self.engine.is_terminating()
    }

    /// Whether a script was stopped for using too much memory.
    pub fn out_of_memory(&self) -> bool {
        self.engine.out_of_memory()
    }

    /// Let scripts run again after V8 stopped one.
    pub fn resume(&mut self) {
        self.engine.cancel_termination();
    }

    /// The document as it stands, and what the page said. The page is
    /// spent by this.
    pub fn into_parts(mut self) -> (Document, Vec<ConsoleEntry>) {
        self.stop_watchdog();
        let document = self.world(World::take_document);
        let console = self.world(World::take_console);
        (document, console)
    }

    /// Tell the watchdog that a script is starting.
    fn enter_script(&self) {
        // Never zero, which says no script runs.
        self.script_started
            .store(clock_ms().max(1), Ordering::Relaxed);
    }

    fn leave_script(&self) {
        self.script_started.store(0, Ordering::Relaxed);
    }

    /// Start the watchdog thread. It ends with [`Page::stop_watchdog`].
    pub fn restart_watchdog(&mut self, started: Instant) {
        self.stop_watchdog();
        self.started = started;
        self.start_watchdog();
    }

    pub(crate) fn start_watchdog(&mut self) {
        let handle = self.engine.handle();
        let script_started = Arc::clone(&self.script_started);
        let interrupted = Arc::clone(&self.interrupted);
        let finished = Arc::new(AtomicBool::new(false));
        let done = Arc::clone(&finished);
        let (timeout, script_time) = (self.budget.timeout, self.budget.script_time);
        let started = self.started;
        let watchdog = std::thread::Builder::new()
            .name("stint-watchdog".to_owned())
            .spawn(move || {
                while !done.load(Ordering::Relaxed) {
                    std::thread::park_timeout(TICK);
                    let running = script_started.load(Ordering::Relaxed);
                    let script_over =
                        running != 0 && clock_ms().saturating_sub(running) >= ms(script_time);
                    if running != 0 && (script_over || started.elapsed() >= timeout) {
                        interrupted.store(true, Ordering::Release);
                        // Nothing to undo: V8 drops the script where it is.
                        // It is told to run again once the load has taken
                        // note, and stopped again here if it must be.
                        handle.terminate_execution();
                    }
                }
            })
            .expect("a watchdog thread");
        self.watchdog = Some((finished, watchdog));
    }

    /// End the watchdog, and wait for it: it must not outlive the isolate.
    fn stop_watchdog(&mut self) {
        if let Some((done, thread)) = self.watchdog.take() {
            done.store(true, Ordering::Relaxed);
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}

/// What `navigator.platform` says for an identity's platform.
fn platform_of(platform: Platform) -> &'static str {
    match platform {
        Platform::Windows => "Win32",
        Platform::Macos => "MacIntel",
        Platform::Linux => "Linux x86_64",
        Platform::Android => "Linux armv8l",
        Platform::Ios => "iPhone",
    }
}

/// The clock the watchdog and the page share: milliseconds since the
/// process started.
fn clock_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

fn ms(duration: Duration) -> u64 {
    duration.as_millis() as u64
}
