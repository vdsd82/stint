//! The engine: one isolate, and the handles to drive and stop it.

use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use v8::{Global, Local, PinScope};

use crate::buffers::{Buffers, allocator};
use crate::context::Context;
use crate::platform::{self, PlatformOptions};

/// One V8 isolate and everything needed to run JavaScript on it.
///
/// An engine is not `Send`: V8 has thread affinity, so it must be created,
/// used and dropped on one thread. [`Engine::terminate`] is the exception; it
/// works from any thread, which is how a watchdog stops a runaway script.
pub struct Engine {
    isolate: v8::OwnedIsolate,
    handle: v8::IsolateHandle,
    /// After the isolate, which points to it: fields are dropped in order.
    memory: Arc<MemoryGuard>,
}

/// What V8 is given to call when a script has filled the heap, or when it is
/// time to look at what else the script holds.
struct MemoryGuard {
    handle: v8::IsolateHandle,
    full: AtomicBool,
    /// Whether V8 was asked to look, and has not yet.
    asked: AtomicBool,
    /// The most bytes in the heap and outside it together, array buffers
    /// apart: those have a limit of their own.
    most: Option<usize>,
    /// What the thread held before there was an engine.
    before: isize,
    buffers: Arc<Buffers>,
}

/// Engine settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EngineOptions {
    pub platform: PlatformOptions,
    /// The most bytes a page may hold: in V8's heap and outside it, and as
    /// much again in array buffers. V8's own limit, for its heap alone, when
    /// `None`. What Stint holds for the page counts if the program uses
    /// [`crate::Counting`].
    pub memory: Option<usize>,
}

/// A way to stop the engine from another thread: what a watchdog and an
/// owner keep, since neither can borrow the engine itself.
#[derive(Clone)]
pub struct Stopper(Arc<MemoryGuard>);

impl Stopper {
    /// Stop whatever JavaScript is running, as soon as V8 next checks. Safe
    /// to call from any thread.
    pub fn stop(&self) {
        self.0.handle.terminate_execution();
    }

    /// Have the script that is running stopped if it holds more memory than
    /// it may. Safe to call from any thread.
    #[allow(unsafe_code)]
    pub(crate) fn check_memory(&self) {
        if self.0.most.is_none() || self.0.asked.swap(true, Ordering::AcqRel) {
            return;
        }
        let data = Arc::as_ptr(&self.0).cast_mut().cast();
        self.0.handle.request_interrupt(look_at_memory, data);
    }
}

impl Engine {
    pub fn new(options: &EngineOptions) -> Self {
        platform::init(&options.platform);
        let buffers = Arc::new(Buffers::new(options.memory));
        let mut params =
            v8::Isolate::create_params().array_buffer_allocator(allocator(Arc::clone(&buffers)));
        if let Some(most) = options.memory {
            params = params.heap_limits(0, most);
        }
        let before = crate::memory::held();
        let mut isolate = v8::Isolate::new(params);
        // Microtasks run when the scheduler says so, not when V8 feels like
        // it, so a script's promises resolve in step with the event loop.
        isolate.set_microtasks_policy(v8::MicrotasksPolicy::Explicit);
        let handle = isolate.thread_safe_handle();
        isolate.set_slot(Rejections::default());
        isolate.set_promise_reject_callback(promise_rejected);
        // Without a listener V8 prints what nobody caught to stdout, which
        // is where the caller's own output goes.
        isolate.add_message_listener(uncaught);
        isolate.set_slot(Uncaught::default());
        let memory = Arc::new(MemoryGuard {
            handle: handle.clone(),
            full: AtomicBool::new(false),
            asked: AtomicBool::new(false),
            most: options.memory,
            before,
            buffers,
        });
        let data = Arc::as_ptr(&memory).cast_mut().cast();
        isolate.add_near_heap_limit_callback(heap_is_full, data);
        Self {
            isolate,
            handle,
            memory,
        }
    }

    /// The promises rejected with no handler since the last call. One that
    /// was caught afterwards is not among them. Call after every microtask
    /// checkpoint: that is when a page has had its chance to catch up.
    pub fn unhandled_rejections(&mut self) -> Vec<Rejection> {
        self.with(|scope| {
            scope
                .get_slot_mut::<Rejections>()
                .map_or_else(Vec::new, |rejections| {
                    std::mem::take(&mut rejections.pending)
                })
        })
    }

    /// The errors V8 reported since the last call, thrown where nothing of
    /// ours could catch them, such as in a microtask.
    pub fn uncaught_errors(&mut self) -> Vec<(String, Global<v8::Value>)> {
        self.isolate
            .get_slot_mut::<Uncaught>()
            .map_or_else(Vec::new, |uncaught| std::mem::take(&mut uncaught.0))
    }

    /// Whether a script was stopped and JavaScript is off until
    /// [`Engine::cancel_termination`].
    pub fn is_terminating(&self) -> bool {
        self.isolate.is_execution_terminating()
    }

    /// Have dates in this time zone from now on, by its IANA name, or with
    /// `None` in the process's own. `false` if there is none of that name.
    ///
    /// `Date` is then in it here and nowhere else. `Intl` asks the process
    /// each time, and so is in the zone any engine was last told.
    pub fn set_timezone(&mut self, zone: Option<&str>) -> bool {
        let (known, changed) = crate::platform::enter_timezone(zone);
        if changed {
            self.with(|scope| {
                scope.date_time_configuration_change_notification(v8::TimeZoneDetection::Skip);
            });
        }
        known
    }

    /// The isolate, for installing slots and other one-off setup.
    pub fn isolate_mut(&mut self) -> &mut v8::Isolate {
        &mut self.isolate
    }

    /// Run `f` with a scope on this isolate and no context entered.
    pub fn with<R>(&mut self, f: impl for<'s, 'i> FnOnce(&mut v8::PinScope<'s, 'i, ()>) -> R) -> R {
        let scope = std::pin::pin!(v8::HandleScope::new(&mut *self.isolate));
        let scope = &mut scope.init();
        f(scope)
    }

    /// Run `f` with `context` entered. This is where JavaScript can run.
    pub fn with_context<R>(
        &mut self,
        context: &Context,
        f: impl for<'s, 'i> FnOnce(&mut v8::PinScope<'s, 'i>) -> R,
    ) -> R {
        self.with(|scope| {
            let context = v8::Local::new(scope, context.handle());
            let mut scope = v8::ContextScope::new(scope, context);
            f(&mut scope)
        })
    }

    /// Create a context from `global_template`, if given.
    pub fn create_context(
        &mut self,
        global_template: Option<v8::Local<'_, v8::ObjectTemplate>>,
    ) -> Context {
        self.with(|scope| Context::new(scope, global_template))
    }

    /// Run every queued microtask until the queue is empty.
    pub fn run_microtasks(&mut self) {
        self.isolate.perform_microtask_checkpoint();
    }

    /// Whether a script was stopped for holding too much memory. The engine should
    /// run no more of the page then.
    pub fn out_of_memory(&self) -> bool {
        self.memory.full.load(Ordering::Acquire)
    }

    /// Bytes of JavaScript heap in use.
    pub fn heap_used(&mut self) -> usize {
        self.isolate.get_heap_statistics().used_heap_size()
    }

    /// Stop whatever JavaScript is running, as soon as V8 next checks. Safe
    /// to call from another thread.
    pub fn terminate(&self) {
        self.handle.terminate_execution();
    }

    /// A way for another thread to stop the engine: what a watchdog
    /// keeps, and the owner of a worker.
    pub fn stopper(&self) -> Stopper {
        Stopper(Arc::clone(&self.memory))
    }

    /// Let JavaScript run again after [`Engine::terminate`].
    pub fn cancel_termination(&mut self) {
        self.isolate.cancel_terminate_execution();
    }

    /// The V8 version this engine was built against.
    pub fn v8_version() -> &'static str {
        v8::VERSION_STRING
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        crate::wrappers::drop_tables(&mut self.isolate);
    }
}

/// What V8 said about errors nobody caught.
#[derive(Default)]
struct Uncaught(Vec<(String, Global<v8::Value>)>);

/// V8's notice of an uncaught error.
#[allow(unsafe_code)]
unsafe extern "C" fn uncaught(message: Local<'_, v8::Message>, value: Local<'_, v8::Value>) {
    // SAFETY: the scope borrows `message`, which is alive for this whole
    // function, and nothing that points into it leaves.
    let scope = std::pin::pin!(unsafe { v8::CallbackScope::new(message) });
    let scope: &mut PinScope<'_, '_> = &mut scope.init();
    let text = message.get(scope).to_rust_string_lossy(scope);
    let value = Global::new(scope, value);
    if let Some(uncaught) = scope.get_slot_mut::<Uncaught>()
        && uncaught.0.len() < 1000
    {
        uncaught.0.push((text, value));
    }
}

/// A promise V8 reported rejected with nobody to catch it.
pub struct Rejection {
    promise: Global<v8::Promise>,
    reason: Option<Global<v8::Value>>,
}

impl Rejection {
    /// Why it was rejected, as a JavaScript value.
    pub fn reason<'s>(&self, scope: &PinScope<'s, '_, ()>) -> Option<Local<'s, v8::Value>> {
        self.reason.as_ref().map(|reason| Local::new(scope, reason))
    }

    /// The promise that was rejected.
    pub fn promise<'s>(&self, scope: &PinScope<'s, '_, ()>) -> Local<'s, v8::Promise> {
        Local::new(scope, &self.promise)
    }
}

/// What V8 has told, and not taken back: promises rejected with no handler.
#[derive(Default)]
struct Rejections {
    pending: Vec<Rejection>,
}

/// The room a script gets to come to the point where it is stopped. No single
/// allocation in V8's heap is larger than half of this, and there may be one
/// under way.
const ROOM: usize = 2 << 30;

/// V8's notice that the heap is nearly full. Unless it gets more room, V8
/// ends the whole process. So it does.
#[allow(unsafe_code)]
unsafe extern "C" fn heap_is_full(data: *mut c_void, limit: usize, _initial: usize) -> usize {
    // SAFETY: `data` is the engine's `MemoryGuard`, which is only ever
    // shared, and outlives the isolate that calls this.
    let memory = unsafe { &*data.cast::<MemoryGuard>() };
    if memory.buffers.explain_full_memory() {
        return limit;
    }
    memory.full.store(true, Ordering::Release);
    memory.handle.terminate_execution();
    limit.saturating_add(ROOM)
}

/// Called by V8 between two steps of a script, after
/// [`Stopper::check_memory`].
#[allow(unsafe_code)]
unsafe extern "C" fn look_at_memory(mut isolate: v8::UnsafeRawIsolatePtr, data: *mut c_void) {
    // SAFETY: `data` is the engine's `MemoryGuard`, which is only ever
    // shared, and outlives the isolate that calls this.
    let memory = unsafe { &*data.cast::<MemoryGuard>() };
    memory.asked.store(false, Ordering::Release);
    // SAFETY: V8 passes the isolate that is running, on its own thread, and
    // the reference is gone when this returns.
    let isolate = unsafe { v8::Isolate::ref_from_raw_isolate_ptr_mut(&mut isolate) };
    let Some(most) = memory.most else {
        return;
    };
    if memory.used(isolate) <= most {
        return;
    }
    // Much of that may be let go of already. A page left with little room
    // would have its garbage collected over and over, and is stopped too.
    isolate.low_memory_notification();
    if memory.used(isolate) > most - most / 8 {
        memory.full.store(true, Ordering::Release);
        memory.handle.terminate_execution();
    }
}

impl MemoryGuard {
    /// The bytes the page holds, array buffers apart.
    fn used(&self, isolate: &mut v8::Isolate) -> usize {
        let heap = isolate.get_heap_statistics().used_heap_size();
        let buffers = self.buffers.used();
        // V8 counts the memory of WebAssembly with that of buffers, and
        // tells the sum to whoever changes it, by nothing here.
        let outside = isolate.adjust_amount_of_external_allocated_memory(0);
        let wasm = usize::try_from(outside)
            .unwrap_or(0)
            .saturating_sub(buffers);
        let held = crate::memory::held().wrapping_sub(self.before);
        let held = usize::try_from(held).unwrap_or(0).saturating_sub(buffers);
        heap + wasm + held
    }
}

/// V8's notice that a promise was rejected, or caught up with.
///
/// V8 hands this callback
/// no scope to make handles in, and opening one is `CallbackScope::new`,
/// which rusty_v8 marks unsafe because the scope borrows what it is opened
/// on. Every other callback gets its scope from V8, or from `MapFnTo`.
#[allow(unsafe_code)]
extern "C" fn promise_rejected(message: v8::PromiseRejectMessage) {
    // SAFETY: the scope borrows `message`, which is alive for this whole
    // function; the scope is closed before the function returns, and
    // nothing that points into it leaves.
    let scope = std::pin::pin!(unsafe { v8::CallbackScope::new(&message) });
    let scope: &mut PinScope<'_, '_, ()> = &mut scope.init();
    match message.get_event() {
        v8::PromiseRejectEvent::PromiseRejectWithNoHandler => {
            // Handles are made before the slot borrows the scope.
            let rejection = Rejection {
                promise: Global::new(scope, message.get_promise()),
                reason: message.get_value().map(|reason| Global::new(scope, reason)),
            };
            if let Some(rejections) = scope.get_slot_mut::<Rejections>() {
                rejections.pending.push(rejection);
            }
        }
        v8::PromiseRejectEvent::PromiseHandlerAddedAfterReject => {
            // Taken off the list while the list only borrows the scope to
            // compare handles; removed once it borrows it to change.
            let promise = message.get_promise();
            let mut caught = Vec::new();
            if let Some(rejections) = scope.get_slot::<Rejections>() {
                for (index, kept) in rejections.pending.iter().enumerate() {
                    if Local::new(scope, &kept.promise).strict_equals(promise.cast()) {
                        caught.push(index);
                    }
                }
            }
            if let Some(rejections) = scope.get_slot_mut::<Rejections>() {
                for index in caught.into_iter().rev() {
                    rejections.pending.remove(index);
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_that_fills_the_heap_is_stopped() {
        let mut engine = Engine::new(&EngineOptions {
            memory: Some(64 << 20),
            ..EngineOptions::default()
        });
        let context = engine.create_context(None);
        let greedy = "const kept = []; for (;;) kept.push(new Array(1e5).fill(1))";
        let error = context
            .eval(&mut engine, greedy, "page.js")
            .expect_err("is stopped");
        assert!(error.terminated);
        assert!(engine.out_of_memory());
    }

    #[test]
    fn buffers_have_a_limit_and_give_back_what_they_took() {
        let mut engine = Engine::new(&EngineOptions::default());
        let context = engine.create_context(None);
        let script = "const kept = []; let said = ''; \
            try { for (;;) kept.push(new ArrayBuffer(3e8)); } catch (e) { said = e.name; } \
            said + kept.length + new Uint8Array(new ArrayBuffer(8)).join('')";
        let value = context.eval(&mut engine, script, "page.js").unwrap();
        assert_eq!(value, crate::JsValue::String("RangeError300000000".into()));
        assert!(!engine.out_of_memory());
    }
}
