//! A realm: one context with the web interfaces installed on it.
//!
//! ```no_run
//! # fn main() {}
//! ```

use std::rc::Rc;
use std::time::Instant;

use stint_js::{Context, Engine, JsError, JsValue, wrappers::WrapperTable};
use v8::{Global, Local, PinScope};

use crate::builder::Templates;
use crate::interop::{Slot, Tagged};
use crate::structured_clone::Sent;
use crate::world::{Interface, Interfaces, Target, World};

/// What a realm says about itself, which is what `navigator` and `location`
/// report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RealmOptions {
    /// The document's absolute URL.
    pub url: String,
    /// The page that led here, if any.
    pub referrer: String,
    pub user_agent: String,
    /// What `navigator.platform` says, such as `Win32`.
    pub platform: String,
    pub language: String,
    pub languages: Vec<String>,
    /// Whether `navigator.webdriver` is true.
    pub webdriver: bool,
    /// The viewport, as `(width, height)`.
    pub viewport: (u32, u32),
    /// Whether this is a dedicated worker's global scope, not a window's.
    pub worker: bool,
    /// Whether that worker runs a module, which has no `importScripts`.
    pub module_worker: bool,
    /// The origin and the base URL of the frame that shows this one,
    /// which an `about:blank` document takes as its own.
    pub inherited: Option<(String, String)>,
}

impl RealmOptions {
    /// A page at `url`, saying what this machine is.
    pub fn new(url: impl Into<String>) -> Self {
        let platform = match std::env::consts::OS {
            "macos" => "MacIntel",
            "windows" => "Win32",
            "linux" => "Linux x86_64",
            other => other,
        };
        Self {
            url: url.into(),
            referrer: String::new(),
            user_agent: String::new(),
            platform: platform.to_owned(),
            language: "en-US".to_owned(),
            languages: vec!["en-US".to_owned(), "en".to_owned()],
            webdriver: true,
            viewport: (1280, 720),
            worker: false,
            module_worker: false,
            inherited: None,
        }
    }

    /// The global scope of a dedicated worker whose script is at `url`.
    pub fn worker(url: impl Into<String>) -> Self {
        Self {
            worker: true,
            ..Self::new(url)
        }
    }
}

/// Why a realm could not be created.
#[derive(Debug, thiserror::Error)]
pub enum RealmError {
    #[error("{0:?} is not an absolute http or https URL")]
    InvalidUrl(String),
}

/// One V8 context with the web interfaces on it, and the world they act on.
///
/// A page is one realm, and so is each frame it shows: all on one isolate,
/// each with a document of its own, which is why a same-origin frame's
/// nodes are reached from its parent's scripts directly.
pub struct Realm {
    context: Context,
    id: u32,
    /// What it was made to say of itself. A realm that makes another, as a
    /// page's does a worker's, hands these on.
    options: RealmOptions,
}

impl Realm {
    /// Create the realm on `engine`, which may have others already.
    pub fn create(engine: &mut Engine, options: &RealmOptions) -> Result<Self, RealmError> {
        let url = url::Url::parse(&options.url)
            .map_err(|_| RealmError::InvalidUrl(options.url.clone()))?;
        // A worker's script may be what a page holds under a blob URL.
        if !matches!(url.as_str(), "about:blank" | "about:srcdoc")
            && !matches!(url.scheme(), "http" | "https" | "blob")
        {
            return Err(RealmError::InvalidUrl(options.url.clone()));
        }
        engine.with(|scope| {
            // What the native functions read is there once per isolate.
            if scope.get_slot::<Slot>().is_none() {
                crate::interop::install(scope);
            }
            if scope.get_slot::<WrapperTable<Tagged>>().is_none() {
                WrapperTable::<Tagged>::install(scope);
            }
        });
        crate::modules::install(engine);
        let (context, id) = engine.with(|scope| {
            let templates = Templates::build(scope);
            // Members go on before the first template turns into a function;
            // after that, a template no longer changes.
            crate::interfaces::install(scope, &templates);
            // The global object is the window's template or a worker's.
            let scope_of = if options.worker {
                Interface::DedicatedWorkerGlobalScope
            } else {
                Interface::Window
            };
            let global = templates.get(scope_of).instance_template(scope);
            let context = Context::new(scope, Some(global));
            let entered = v8::Local::new(scope, context.handle());
            // The realm is known to the native functions before any of
            // them runs, as installing the interfaces runs some.
            let kept = Global::new(scope, entered);
            let id = scope
                .get_slot_mut::<Slot>()
                .expect("the realms")
                .push(World::new(options), kept);
            entered.set_slot(Rc::new(id));
            let mut scope = v8::ContextScope::new(scope, entered);
            publish(&mut scope, &templates, options.worker);
            crate::resources::install(&mut scope, options.worker);
            (context, id)
        });
        let realm = Self {
            context,
            id,
            options: options.clone(),
        };
        Ok(realm)
    }

    pub fn context(&self) -> &Context {
        &self.context
    }

    /// The realm's id on its isolate, which its wrappers carry.
    pub fn id(&self) -> u32 {
        self.id
    }

    /// Let the scripts of `other` reach this realm's window and its
    /// objects freely, as a same-origin frame's reach one another's: the
    /// two then have the same security token. Realms that are not so
    /// related keep V8's refusal between them, whatever is handed over.
    pub fn trust(&self, engine: &mut Engine, other: &Realm) {
        let token = other.with(engine, |scope| {
            let token = scope.get_current_context().get_security_token(scope);
            Global::new(scope, token)
        });
        self.with(engine, |scope| {
            let token = v8::Local::new(scope, &token);
            scope.get_current_context().set_security_token(token);
        });
    }

    /// Take the realm back from those it trusts: its window is its own
    /// again, as a frame's is once it has moved to another origin.
    pub fn untrust(&self, engine: &mut Engine) {
        self.with(engine, |scope| {
            // A token nothing else has.
            let token = v8::Object::new(scope);
            scope.get_current_context().set_security_token(token.into());
        });
    }

    /// What the realm says of itself, as it was told to.
    pub fn options(&self) -> &RealmOptions {
        &self.options
    }

    /// Run a classic script.
    pub fn eval(&self, engine: &mut Engine, source: &str, name: &str) -> Result<JsValue, JsError> {
        self.context.eval(engine, source, name)
    }

    /// Run `f` with the context entered: the place for calling functions.
    pub fn with<R>(&self, engine: &mut Engine, f: impl FnOnce(&mut PinScope<'_, '_>) -> R) -> R {
        engine.with_context(&self.context, f)
    }

    /// Run `f` with the world, on the isolate's thread.
    pub fn with_world<R>(&self, engine: &mut Engine, f: impl FnOnce(&mut World) -> R) -> R {
        self.with(engine, |scope| {
            let mut world = crate::interop::world_mut(scope);
            f(&mut world)
        })
    }

    /// Run every queued microtask, then say what promises were left
    /// rejected with nobody to catch them, as a browser does at the end of
    /// its microtasks. What the window's listeners for those then queue
    /// runs too, but listeners that never stop failing wait their turn.
    pub fn run_microtasks(&self, engine: &mut Engine) {
        for _ in 0..16 {
            if !self.checkpoint(engine) {
                break;
            }
        }
    }

    /// One round of it. Whether anything was reported.
    fn checkpoint(&self, engine: &mut Engine) -> bool {
        engine.run_microtasks();
        let uncaught = engine.uncaught_errors();
        let reported = !uncaught.is_empty();
        if reported {
            self.with(engine, |scope| {
                for (text, value) in uncaught {
                    let value = v8::Local::new(scope, &value);
                    if !crate::hooks::error(scope, &text, None, Some(value)) {
                        crate::interop::world_mut(scope).log(crate::world::Level::Uncaught, text);
                    }
                }
            });
        }
        let unhandled = engine.unhandled_rejections();
        if unhandled.is_empty() {
            return reported;
        }
        self.with(engine, |scope| {
            for rejection in unhandled {
                if crate::hooks::rejection(scope, &rejection) {
                    continue;
                }
                let mut error = stint_js::JsError::message("unknown reason");
                if let Some(reason) = rejection.reason(scope) {
                    error.describe_value(scope, reason);
                }
                crate::interop::world_mut(scope).log(
                    crate::world::Level::Uncaught,
                    format!("Uncaught (in promise) {}", error.describe()),
                );
            }
        });
        true
    }

    /// Report an error no script caught: an `error` event at the window,
    /// and the console unless a listener cancelled it.
    pub fn report(&self, engine: &mut Engine, error: &JsError) {
        self.with(engine, |scope| crate::hooks::uncaught(scope, error));
    }

    /// Fire an event the engine itself makes. `Ok(false)` when a listener
    /// cancelled it with `preventDefault`; `Err` when V8 stopped a listener.
    pub fn fire(
        &self,
        engine: &mut Engine,
        target: Target,
        interface: Interface,
        kind: &str,
        bubbles: bool,
        cancelable: bool,
    ) -> Result<bool, JsError> {
        self.with(engine, |scope| {
            v8::tc_scope!(let tc, scope);
            match crate::events::fire(tc, target, interface, kind, bubbles, cancelable) {
                Ok(event) => Ok(tc_slot_world(tc)
                    .event(event)
                    .is_some_and(|event| !event.default_prevented)),
                // Only a listener V8 stopped fails a dispatch.
                Err(_) => Err(stint_js::JsError::terminated()),
            }
        })
    }

    /// Hand the global scope a message, as the thread running a worker
    /// does with what its owner posted: a `message` event whose data is
    /// `sent` read back in this realm, or a `messageerror` event when it
    /// cannot be. `Err` when V8 stopped a listener.
    pub fn deliver_message(&self, engine: &mut Engine, sent: &Sent) -> Result<(), JsError> {
        self.with(engine, |scope| {
            v8::tc_scope!(let tc, scope);
            let data = crate::structured_clone::read(tc, sent);
            let event = message_event(
                tc,
                if data.is_some() {
                    "message"
                } else {
                    "messageerror"
                },
                data,
            );
            let Some(event) = event else {
                return Err(stint_js::caught!(tc));
            };
            dispatched(tc, event).ok_or_else(|| stint_js::caught!(tc))
        })
    }

    /// Hand the window what other frames posted to it: a `message` event
    /// for each, saying which origin posted it and through which window,
    /// and none for one that asked for another origin. `Err` when V8
    /// stopped a listener.
    pub fn deliver_posted(&self, engine: &mut Engine) -> Result<(), JsError> {
        self.with(engine, |scope| {
            let posted = crate::interop::world_mut(scope).frames.take_posted();
            if posted.is_empty() {
                return Ok(());
            }
            v8::tc_scope!(let tc, scope);
            for post in posted {
                deliver_one(tc, post)?.ok_or_else(|| stint_js::caught!(tc))?;
            }
            Ok(())
        })
    }

    /// Fire an event at the `Worker` object a script made under `id`.
    /// `Ok(None)` when the page has no such worker, which `terminate()`
    /// accounts for; otherwise, whether a listener cancelled it. `Err`
    /// when V8 stopped a listener.
    pub fn worker_event(
        &self,
        engine: &mut Engine,
        id: u64,
        event: WorkerEvent<'_>,
    ) -> Result<Option<bool>, JsError> {
        self.with(engine, |scope| {
            v8::tc_scope!(let tc, scope);
            let object = crate::interop::world(tc)
                .workers
                .objects
                .get(&id)
                .map(|kept| crate::interop::local(tc, kept));
            let Some(object) = object else {
                return Ok(None);
            };
            let event = match event {
                WorkerEvent::Message(sent) => {
                    let data = crate::structured_clone::read(tc, sent);
                    message_event(
                        tc,
                        if data.is_some() {
                            "message"
                        } else {
                            "messageerror"
                        },
                        data,
                    )
                }
                WorkerEvent::Error(error) => {
                    let init = v8::Object::new(tc);
                    // A handler may cancel it, which keeps it off the console.
                    set_on(tc, init, "cancelable", crate::interop::boolean(tc, true))?;
                    set_on(
                        tc,
                        init,
                        "message",
                        crate::interop::string(tc, error.message),
                    )?;
                    for (key, value) in [
                        (
                            "filename",
                            error.resource.map(|text| crate::interop::string(tc, text)),
                        ),
                        (
                            "lineno",
                            error
                                .line
                                .map(|line| crate::interop::number(tc, line.into())),
                        ),
                        (
                            "colno",
                            error
                                .column
                                .map(|column| crate::interop::number(tc, column.into())),
                        ),
                    ] {
                        if let Some(value) = value {
                            set_on(tc, init, key, value)?;
                        }
                    }
                    event_of(tc, "ErrorEvent", "error", Some(init))
                }
                WorkerEvent::Failed => {
                    let init = v8::Object::new(tc);
                    set_on(tc, init, "cancelable", crate::interop::boolean(tc, true))?;
                    event_of(tc, "Event", "error", Some(init))
                }
            };
            let Some(event) = event else {
                return Err(stint_js::caught!(tc));
            };
            let dispatch = object
                .get(tc, crate::interop::name(tc, "dispatchEvent").cast())
                .filter(|method| method.is_function())
                .and_then(|method| method.to_object(tc))
                .map(|method| method.cast::<v8::Function>());
            let Some(dispatch) = dispatch else {
                return Err(JsError::message(
                    "the worker object does not dispatch events",
                ));
            };
            let back = dispatch
                .call(tc, object.into(), &[event])
                .ok_or_else(|| stint_js::caught!(tc))?;
            Ok(Some(back.boolean_value(tc)))
        })
    }

    /// Run the timers due at `now`, oldest first. Returns how many ran.
    /// A callback that throws is reported to the console and does not stop
    /// the others.
    pub fn run_due_timers(&self, engine: &mut Engine, now: Instant) -> usize {
        let mut ran = 0;
        while matches!(self.run_due_timer(engine, now), TimerRun::Ran) {
            ran += 1;
        }
        ran
    }

    /// Run the timer that has waited longest, if one is due at `now`.
    /// The load decides how many to run, so that an interval that re-arms
    /// itself at once cannot keep it for good. Whether V8 stopped the
    /// callback is reported here, because the isolate does not remember
    /// it for long: the stop is delivered as an exception, and then gone.
    pub fn run_due_timer(&self, engine: &mut Engine, now: Instant) -> TimerRun {
        let Some(timer) = self.with_world(engine, |world| world.pop_due_timer(now)) else {
            return TimerRun::None;
        };
        let mut stopped = false;
        self.with(engine, |scope| {
            v8::tc_scope!(let tc, scope);
            let callback = crate::interop::local(tc, &timer.callback);
            let args: Vec<v8::Local<v8::Value>> = if timer.frame {
                vec![crate::interop::number(tc, crate::interop::world(tc).elapsed(now)).cast()]
            } else {
                timer
                    .args
                    .iter()
                    .map(|arg| crate::interop::local(tc, arg).cast())
                    .collect()
            };
            if callback
                .call(tc, crate::interop::undefined(tc), &args)
                .is_none()
            {
                let error = stint_js::caught!(tc);
                stopped = error.terminated;
                if !stopped {
                    tc.reset();
                    crate::hooks::uncaught(tc, &error);
                }
            }
        });
        if stopped {
            TimerRun::Stopped
        } else {
            TimerRun::Ran
        }
    }
}

/// Set `key` to `value` on `object`. `Err` when JavaScript threw.
fn set_on<'s>(
    scope: &PinScope<'s, '_>,
    object: Local<'s, v8::Object>,
    key: &str,
    value: Local<'s, v8::Value>,
) -> Result<(), JsError> {
    // A plain object takes a property without running anything; only V8
    // being stopped fails this, and the caller's next call reports that.
    object
        .set(scope, crate::interop::name(scope, key).cast(), value)
        .map(|_| ())
        .ok_or_else(JsError::terminated)
}

/// Dispatch `event` at the global scope. `None` when JavaScript threw,
/// or when the scope does not dispatch events.
fn dispatched<'s>(tc: &mut PinScope<'s, '_>, event: Local<'s, v8::Value>) -> Option<()> {
    let global = crate::interop::window(tc);
    let dispatch = global
        .get(tc, crate::interop::name(tc, "dispatchEvent").cast())
        .filter(|method| method.is_function())
        .and_then(|method| method.to_object(tc))
        .map(|object| object.cast::<v8::Function>());
    let dispatch = dispatch?;
    dispatch.call(tc, global.into(), &[event]).map(|_| ())
}

/// Deliver one posted message at the global scope: `message` with a copy
/// of the data, the origin of the frame that posted, and that frame's
/// window as this realm may have it. Nothing, when the poster asked for
/// another origin than this frame's.
fn deliver_one(
    tc: &mut PinScope<'_, '_>,
    post: crate::frames::Post,
) -> Result<Option<()>, JsError> {
    if post.for_origin != "*"
        && post.for_origin != "/"
        && post.for_origin != tc_slot_world(tc).origin()
    {
        return Ok(Some(()));
    }
    let data = crate::structured_clone::read(tc, &post.data);
    let init = v8::Object::new(tc);
    if let Some(data) = data {
        set_on(tc, init, "data", data)?;
    }
    set_on(tc, init, "origin", crate::interop::string(tc, &post.origin))?;
    let source = crate::frames::reach(tc, post.from);
    set_on(tc, init, "source", source.into())?;
    Ok(event_of(tc, "MessageEvent", "message", Some(init)).and_then(|event| dispatched(tc, event)))
}

/// A `MessageEvent` of `kind` made as a script would make it, with `data`
/// when it has any. `None` when JavaScript threw.
fn message_event<'s>(
    scope: &PinScope<'s, '_>,
    kind: &str,
    data: Option<Local<'s, v8::Value>>,
) -> Option<Local<'s, v8::Value>> {
    let init = v8::Object::new(scope);
    if let Some(data) = data {
        init.set(scope, crate::interop::name(scope, "data").cast(), data)?;
    }
    event_of(scope, "MessageEvent", kind, Some(init))
}

/// An event of the class `interface`, as a script would make it with
/// `init`. `None` when JavaScript threw.
fn event_of<'s>(
    scope: &PinScope<'s, '_>,
    interface: &str,
    kind: &str,
    init: Option<Local<'s, v8::Object>>,
) -> Option<Local<'s, v8::Value>> {
    let global = crate::interop::window(scope);
    let made = global
        .get(scope, crate::interop::name(scope, interface).cast())
        .filter(|made| made.is_function())?;
    let made = made.to_object(scope)?.cast::<v8::Function>();
    let mut passed: Vec<Local<v8::Value>> = vec![crate::interop::string(scope, kind)];
    if let Some(init) = init {
        passed.push(init.into());
    }
    let event: Local<v8::Value> = made
        .new_instance(scope, &passed)
        .map(|event| event.into())?;
    Some(event)
}

/// What a page's `Worker` object hears of its worker.
pub enum WorkerEvent<'a> {
    /// What the worker posted.
    Message(&'a Sent),
    /// A script of the worker threw, and nothing caught it.
    Error(WorkerError<'a>),
    /// The worker's script could not be had.
    Failed,
}

/// An error no script caught in a worker, as its page's `Worker` object
/// hears of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkerError<'a> {
    pub message: &'a str,
    pub resource: Option<&'a str>,
    pub line: Option<u32>,
    pub column: Option<u32>,
}

/// What came of asking for one timer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimerRun {
    /// None was due.
    None,
    /// The callback ran, or threw.
    Ran,
    /// V8 stopped the callback.
    Stopped,
}

fn tc_slot_world<'a>(tc: &'a PinScope<'_, '_>) -> std::cell::Ref<'a, World> {
    crate::interop::world(tc)
}

/// Expose the constructors, keep the prototypes for making wrappers, and
/// put the global's own objects in place. A worker's global has only what
/// the IDL exposes to workers, with its interface's members as its own
/// properties, as a browser's has.
fn publish(scope: &mut PinScope<'_, '_>, templates: &Templates<'_>, worker: bool) {
    let global = crate::interop::window(scope);
    let scope_of = if worker { "Worker" } else { "Window" };
    let mut prototypes = Vec::new();
    let mut constructors = Vec::new();
    let mut instances = Vec::new();
    for interface in Interface::ALL {
        let template = templates.get(interface);
        let Some(function) = template.get_function(scope) else {
            continue;
        };
        let prototype = function
            .get(scope, crate::interop::name(scope, "prototype").cast())
            .and_then(|prototype| prototype.to_object(scope))
            .unwrap_or_else(|| v8::Object::new(scope));
        // The constructors are the global object's own, and not enumerable,
        // as in a browser: those this global scope is given.
        if interface.exposed_to(scope_of) {
            let _ = global.define_own_property(
                scope,
                crate::interop::name(scope, interface.name()),
                function.cast(),
                v8::PropertyAttribute::DONT_ENUM,
            );
        }
        constructors.push(Global::new(scope, function));
        prototypes.push(Global::new(scope, prototype));
        instances.push(Global::new(scope, template.instance_template(scope)));
    }
    let form = Global::new(scope, crate::builder::form_template(scope, templates));
    crate::interop::world_mut(scope)
        .install_interfaces(Interfaces::new(prototypes, constructors, instances).with_form(form));
    for kept in templates.kept() {
        crate::interop::world_mut(scope)
            .kept
            .insert(kept.name, (kept.get, kept.set));
    }
    crate::bindings::publish(scope, templates);
    crate::dom_exception::publish(scope);
    if worker {
        for interface in [
            Interface::WorkerGlobalScope,
            Interface::DedicatedWorkerGlobalScope,
        ] {
            own_members(scope, interface);
        }
        crate::window::publish_worker(scope);
    } else {
        crate::window::publish(scope);
    }
}

/// A global interface's members are the global object's own properties,
/// as a browser's are. They stay on the prototype too.
fn own_members(scope: &mut PinScope<'_, '_>, interface: Interface) {
    let global = crate::interop::window(scope);
    let Some(kept) = crate::interop::prototype(scope, interface) else {
        return;
    };
    let prototype = crate::interop::local(scope, &kept);
    let asked = v8::GetPropertyNamesArgsBuilder::new()
        .mode(v8::KeyCollectionMode::OwnOnly)
        .property_filter(v8::PropertyFilter::ALL_PROPERTIES)
        .build();
    let Some(names) = prototype.get_own_property_names(scope, asked) else {
        return;
    };
    for index in 0..names.length() {
        let Some(name) = names.get_index(scope, index) else {
            continue;
        };
        let Ok(name) = v8::Local::<v8::Name>::try_from(name) else {
            continue;
        };
        if name.is_string() && name.to_rust_string_lossy(scope) == "constructor" {
            continue;
        }
        let Some(described) = prototype.get_own_property_descriptor(scope, name.cast()) else {
            continue;
        };
        let Ok(described) = v8::Local::<v8::Object>::try_from(described) else {
            continue;
        };
        if let Some(descriptor) = described_property(scope, described) {
            let _ = global.define_property(scope, name, &descriptor);
        }
    }
}

/// The object `Object.getOwnPropertyDescriptor` answers, as what defines a
/// property with.
fn described_property<'s>(
    scope: &PinScope<'s, '_>,
    described: Local<'s, v8::Object>,
) -> Option<v8::PropertyDescriptor> {
    let key = |name: &str| crate::interop::name(scope, name);
    let flag = |name: &str| {
        described
            .get(scope, key(name).cast())
            .filter(|value| value.is_boolean())
            .map(|value| value.boolean_value(scope))
            .unwrap_or(false)
    };
    let mut property = if described.has_own_property(scope, key("writable")) == Some(true) {
        v8::PropertyDescriptor::new_from_value_writable(
            described.get(scope, key("value").cast())?,
            flag("writable"),
        )
    } else {
        let none = crate::interop::undefined(scope);
        v8::PropertyDescriptor::new_from_get_set(
            described.get(scope, key("get").cast())?,
            described
                .get(scope, key("set").cast())
                .filter(|set| !set.is_undefined())
                .unwrap_or(none),
        )
    };
    property.set_enumerable(flag("enumerable"));
    property.set_configurable(flag("configurable"));
    Some(property)
}
