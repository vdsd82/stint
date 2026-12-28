//! A realm: one context with the web interfaces installed on it.
//!
//! ```no_run
//! # fn main() {}
//! ```

use std::time::Instant;

use stint_js::{Context, Engine, JsError, JsValue, wrappers::WrapperTable};
use v8::{Global, PinScope};

use crate::builder::Templates;
use crate::interop::{Slot, Tagged};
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
pub struct Realm {
    context: Context,
}

impl Realm {
    /// Create the realm on `engine`. The isolate must not have one already.
    pub fn create(engine: &mut Engine, options: &RealmOptions) -> Result<Self, RealmError> {
        let url = url::Url::parse(&options.url)
            .map_err(|_| RealmError::InvalidUrl(options.url.clone()))?;
        if url.as_str() != "about:blank" && !matches!(url.scheme(), "http" | "https") {
            return Err(RealmError::InvalidUrl(options.url.clone()));
        }
        engine
            .isolate_mut()
            .set_slot(Slot::new(World::new(options)));
        crate::modules::install(engine);
        engine.with(WrapperTable::<Tagged>::install);
        let context = engine.with(|scope| {
            let templates = Templates::build(scope);
            // Members go on before the first template turns into a function;
            // after that, a template no longer changes.
            crate::interfaces::install(scope, &templates);
            crate::accessor::intercept(scope, &templates);
            crate::interop::world_mut(scope).inherit_accessors();
            let facets = crate::facets::Facets::build(scope);
            let global = templates.get(Interface::Window).instance_template(scope);
            let context = Context::new(scope, Some(global));
            let entered = v8::Local::new(scope, context.handle());
            let mut scope = v8::ContextScope::new(scope, entered);
            publish(&mut scope, &templates, facets);
            crate::resources::install(&mut scope);
            context
        });
        let realm = Self { context };
        Ok(realm)
    }

    pub fn context(&self) -> &Context {
        &self.context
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
        engine.with(|scope| {
            let mut world = crate::interop::world_mut(scope);
            f(&mut world)
        })
    }

    /// Run every queued microtask, then say what promises were left
    /// rejected with nobody to catch them, as a browser does at the end of
    /// its microtasks.
    pub fn run_microtasks(&self, engine: &mut Engine) {
        engine.run_microtasks();
        let unhandled = engine.unhandled_rejections();
        if unhandled.is_empty() {
            return;
        }
        self.with(engine, |scope| {
            for rejection in unhandled {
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
                    let text = format!("Uncaught {}", error.describe());
                    crate::interop::world_mut(tc).log(crate::world::Level::Uncaught, text);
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
/// put the window's own objects in place.
fn publish(scope: &mut PinScope<'_, '_>, templates: &Templates<'_>, facets: crate::facets::Facets) {
    let global = crate::interop::window(scope);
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
        // as in a browser.
        let _ = global.define_own_property(
            scope,
            crate::interop::name(scope, interface.name()),
            function.cast(),
            v8::PropertyAttribute::DONT_ENUM,
        );
        constructors.push(Global::new(scope, function));
        prototypes.push(Global::new(scope, prototype));
        instances.push(Global::new(scope, template.instance_template(scope)));
    }
    crate::interop::world_mut(scope).install_interfaces(Interfaces::new(
        prototypes,
        constructors,
        instances,
        facets,
    ));
    crate::events::constants(scope, templates);
    crate::bindings::publish(scope, templates);
    crate::dom_exception::publish(scope, templates);
    crate::window::publish(scope);
}
