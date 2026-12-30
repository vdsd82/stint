//! The watchdog: a thread that stops an isolate when the script running has
//! taken longer than it may, or when the load it is part of is out of time.
//!
//! V8 runs on one thread. The watchdog is another one, which tells the
//! isolate to stop as soon as V8 next checks. It keeps watching until told
//! to stop, because the script after one that was stopped would run away
//! just the same.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::Stopper;

/// How often the watchdog looks at the clock.
const TICK: Duration = Duration::from_millis(2);

/// How often a script that keeps running has its memory looked at.
const LOOK: Duration = Duration::from_millis(16);

/// What the watched thread tells the watchdog, and what it is told.
///
/// Before each script, it stores when the script began, and after the
/// script, that none is running. It reads `interrupted` to learn that a
/// script was stopped.
#[derive(Clone, Default)]
pub struct Watched {
    /// When the script running now began, in milliseconds since the
    /// process started; zero while no script runs.
    pub script_started: Arc<AtomicU64>,
    /// Set once the watchdog has stopped something, and not before the
    /// load has taken note.
    pub interrupted: Arc<AtomicBool>,
    /// Set by whoever ends the load from elsewhere, where the isolate is
    /// not theirs to stop: the watchdog stops the script running.
    pub stop: Arc<AtomicBool>,
}

impl Watched {
    /// A script is starting.
    pub fn enter_script(&self) {
        // Never zero, which says no script runs.
        self.script_started
            .store(clock_ms().max(1), Ordering::Relaxed);
    }

    /// The script is done.
    pub fn leave_script(&self) {
        self.script_started.store(0, Ordering::Relaxed);
    }
}

/// The thread that watches one isolate. It ends with [`Watchdog::stop`],
/// which must come before the isolate is dropped.
pub struct Watchdog {
    done: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Watchdog {
    /// Watch the isolate `stopper` stops, for a load that began at
    /// `started`.
    pub fn start(
        stopper: Stopper,
        watched: &Watched,
        timeout: Duration,
        script_time: Duration,
        started: Instant,
    ) -> Self {
        let (done, thread) = spawn(stopper, watched, timeout, script_time, started);
        Self {
            done,
            thread: Some(thread),
        }
    }

    /// Stop watching, and wait for the thread: it must not outlive the
    /// isolate.
    pub fn stop(&mut self) {
        if let Some(thread) = self.thread.take() {
            self.done.store(true, Ordering::Relaxed);
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        self.stop();
    }
}

fn spawn(
    stopper: Stopper,
    watched: &Watched,
    timeout: Duration,
    script_time: Duration,
    started: Instant,
) -> (Arc<AtomicBool>, JoinHandle<()>) {
    let script_started = Arc::clone(&watched.script_started);
    let interrupted = Arc::clone(&watched.interrupted);
    let stop = Arc::clone(&watched.stop);
    let finished = Arc::new(AtomicBool::new(false));
    let done = Arc::clone(&finished);
    let thread = std::thread::Builder::new()
        .name("stint-watchdog".to_owned())
        .spawn(move || {
            let mut looked = Instant::now();
            while !done.load(Ordering::Relaxed) {
                std::thread::park_timeout(TICK);
                let running = script_started.load(Ordering::Relaxed);
                let script_over =
                    running != 0 && clock_ms().saturating_sub(running) >= ms(script_time);
                let out_of_time = started.elapsed() >= timeout;
                if running != 0 && (script_over || out_of_time || stop.load(Ordering::Acquire)) {
                    interrupted.store(true, Ordering::Release);
                    // Nothing to undo: V8 drops the script where it is.
                    // It is told to run again once the load has taken
                    // note, and stopped again here if it must be.
                    stopper.stop();
                } else if running == 0 {
                    looked = Instant::now();
                } else if looked.elapsed() >= LOOK {
                    looked = Instant::now();
                    stopper.check_memory();
                }
            }
        })
        .expect("a watchdog thread");
    (finished, thread)
}

/// The clock the watchdog and the watched thread share: milliseconds
/// since the process started.
fn clock_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

fn ms(duration: Duration) -> u64 {
    duration.as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_watchdog_stops_a_script_that_runs_past_its_time() {
        let mut engine = crate::Engine::new(&crate::EngineOptions::default());
        let context = engine.create_context(None);
        let watched = Watched::default();
        let mut watchdog = Watchdog::start(
            engine.stopper(),
            &watched,
            Duration::from_secs(60),
            Duration::from_millis(30),
            Instant::now(),
        );
        watched.enter_script();
        let error = context
            .eval(&mut engine, "for (;;) {}", "page.js")
            .expect_err("is stopped");
        watched.leave_script();
        assert!(error.terminated);
        assert!(watched.interrupted.load(Ordering::Acquire));
        watchdog.stop();
        // Told to run again, it does.
        engine.cancel_termination();
        assert_eq!(
            context.eval(&mut engine, "21 * 2", "page.js").unwrap(),
            crate::JsValue::Number(42.0)
        );
    }

    #[test]
    fn a_watchdog_leaves_a_script_that_finishes_in_time_alone() {
        let mut engine = crate::Engine::new(&crate::EngineOptions::default());
        let context = engine.create_context(None);
        let watched = Watched::default();
        let watchdog = Watchdog::start(
            engine.stopper(),
            &watched,
            Duration::from_secs(60),
            Duration::from_secs(30),
            Instant::now(),
        );
        watched.enter_script();
        let sum = context
            .eval(
                &mut engine,
                "[1, 2, 3].reduce((a, b) => a + b, 0)",
                "page.js",
            )
            .unwrap();
        watched.leave_script();
        assert_eq!(sum, crate::JsValue::Number(6.0));
        std::thread::sleep(Duration::from_millis(10));
        assert!(!watched.interrupted.load(Ordering::Acquire));
        drop(watchdog);
    }

    #[test]
    fn a_watchdog_stops_a_script_when_asked_from_elsewhere() {
        let mut engine = crate::Engine::new(&crate::EngineOptions::default());
        let context = engine.create_context(None);
        let watched = Watched::default();
        let mut watchdog = Watchdog::start(
            engine.stopper(),
            &watched,
            Duration::from_secs(60),
            Duration::from_secs(30),
            Instant::now(),
        );
        watched.enter_script();
        // Another thread ends the load: the script is stopped from here,
        // where the isolate is alive, and not from there.
        let stop = Arc::clone(&watched.stop);
        let asker = std::thread::spawn(move || stop.store(true, Ordering::Release));
        asker.join().unwrap();
        let error = context
            .eval(&mut engine, "for (;;) {}", "worker.js")
            .expect_err("is stopped");
        watched.leave_script();
        assert!(error.terminated);
        assert!(watched.interrupted.load(Ordering::Acquire));
        watchdog.stop();
    }
}
