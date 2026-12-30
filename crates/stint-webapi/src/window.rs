//! The window: what it says about itself, its console and timers, and the
//! `navigator`, `location`, `screen`, `history` and `performance` objects.

use url::Position;

use v8::{Global, Local, ObjectTemplate, PinScope, ReturnValue, Value};

use crate::builder::{Templates, accessor, method, method_taking, object_method, readonly};
use crate::frames;
use crate::interop::{
    self, Args, PropArgs, Rv, Thrown, array, boolean, local, null, number, object, record, run,
    run_setter, string,
};
use crate::world::{Interface, Level};

/// The window objects with a getter by their own name.
const OBJECTS: [&str; 7] = [
    "location",
    "navigator",
    "console",
    "screen",
    "history",
    "performance",
    "crypto",
];

/// Fill in the window interface. The window's instance template is the
/// global object's, so these are the global's own properties.
pub fn install(scope: &PinScope<'_, '_, ()>, templates: &Templates<'_>) {
    let window = templates.instance(scope, Interface::Window);
    readonly(scope, window, "document", window_document);
    for name in OBJECTS {
        readonly(scope, window, name, object_get);
    }
    accessor(scope, window, "name", name_get, name_set);
    for name in ["innerWidth", "outerWidth"] {
        readonly(scope, window, name, viewport_width);
    }
    for name in ["innerHeight", "outerHeight"] {
        readonly(scope, window, name, viewport_height);
    }
    readonly(scope, window, "devicePixelRatio", one_get);
    for name in [
        "scrollX",
        "scrollY",
        "pageXOffset",
        "pageYOffset",
        "screenX",
        "screenY",
        "scrollLeft",
        "scrollTop",
    ] {
        readonly(scope, window, name, zero_get);
    }
    readonly(scope, window, "closed", false_get);
    readonly(scope, window, "opener", null_get);
    for name in ["self", "window", "frames"] {
        readonly(scope, window, name, self_get);
    }
    readonly(scope, window, "parent", parent_get);
    readonly(scope, window, "top", top_get);
    readonly(scope, window, "length", length_get);
    readonly(scope, window, "frameElement", frame_element_get);
    // `window[0]` is the first frame the window shows.
    window.set_indexed_property_handler(
        v8::IndexedPropertyHandlerConfiguration::new().getter(interop::item(frame_at)),
    );
    // `window.menu` is the element whose `id` that is, as long as nothing
    // else is called so.
    window.set_named_property_handler(
        v8::NamedPropertyHandlerConfiguration::new()
            .getter(interop::asked(element_named))
            .query(interop::queried(named_query))
            .enumerator(interop::named(named_all))
            .flags(
                v8::PropertyHandlerFlags::ONLY_INTERCEPT_STRINGS
                    | v8::PropertyHandlerFlags::NON_MASKING,
            ),
    );
    accessor(
        scope,
        window,
        "event",
        crate::hooks::current_event,
        event_set,
    );
    readonly(scope, window, "origin", origin_get);
    readonly(scope, window, "status", status_get);

    let prototype = templates.prototype(scope, Interface::Window);
    shared(scope, prototype);
    // `postMessage` is of the window it is called on, and is posted from
    // the frame whose script calls it: one from each realm, which no other
    // member needs, so it is not registered to answer for its receiver.
    prototype.set_with_attr(
        interop::name(scope, "postMessage"),
        v8::FunctionTemplate::builder(post_message)
            .length(1)
            .build(scope)
            .cast(),
        v8::PropertyAttribute::NONE,
    );
    method(
        scope,
        prototype,
        "requestAnimationFrame",
        request_animation_frame,
    );
    method(scope, prototype, "cancelAnimationFrame", clear_timer);
    method(
        scope,
        prototype,
        "requestIdleCallback",
        request_idle_callback,
    );
    method(scope, prototype, "cancelIdleCallback", clear_timer);
    method(scope, prototype, "getComputedStyle", get_computed_style);
    method(scope, prototype, "alert", alert);
    method(scope, prototype, "confirm", confirm);
    method(scope, prototype, "prompt", prompt);
    method(scope, prototype, "getSelection", null_method);
    method(scope, prototype, "open", null_method);
    for name in [
        "scrollTo", "scrollBy", "scroll", "resizeTo", "resizeBy", "moveTo", "moveBy", "stop",
        "focus", "blur",
    ] {
        method(scope, prototype, name, nothing);
    }
}

/// What a window and a worker's global share: the timers, `atob`, `btoa`
/// and `queueMicrotask`, and the `console`, `performance` and `crypto`
/// objects. They go on a worker's global as on a window's, as its own
/// properties.
pub fn install_shared(scope: &PinScope<'_, '_, ()>, templates: &Templates<'_>) {
    let worker = templates.instance(scope, Interface::DedicatedWorkerGlobalScope);
    for name in ["console", "performance", "crypto"] {
        readonly(scope, worker, name, object_get);
    }
    shared(scope, worker);
}

/// The timers and the rest, each saying how many arguments it takes.
fn shared(scope: &PinScope<'_, '_, ()>, onto: Local<'_, ObjectTemplate>) {
    method_taking(scope, onto, "setTimeout", 1, set_timeout);
    method_taking(scope, onto, "setInterval", 1, set_interval);
    method_taking(scope, onto, "clearTimeout", 1, clear_timer);
    method_taking(scope, onto, "clearInterval", 1, clear_timer);
    method_taking(scope, onto, "atob", 1, atob);
    method_taking(scope, onto, "btoa", 1, btoa);
    method_taking(scope, onto, "queueMicrotask", 1, queue_microtask);
}

/// Build the objects a worker's global keeps.
pub fn publish_worker(scope: &PinScope<'_, '_>) {
    let console = make_console(scope);
    let performance = make_performance(scope);
    let crypto = make_crypto(scope);
    let mut world = interop::world_mut(scope);
    for (name, made) in [
        ("console", console),
        ("performance", performance),
        ("crypto", crypto),
    ] {
        world.set_object(name, Global::new(scope, made));
    }
    claim_console(scope);
}

/// `performance`: when the realm began, how long since, and nothing to
/// measure, since nothing is timed.
fn make_performance<'s>(scope: &PinScope<'s, '_>) -> Local<'s, v8::Object> {
    let performance = object(scope);
    let _ = performance.set_accessor_with_configuration(
        scope,
        interop::name(scope, "timeOrigin"),
        v8::AccessorConfiguration::new(interop::read(performance_time_origin))
            .property_attribute(v8::PropertyAttribute::NONE),
    );
    object_method(scope, performance, "now", performance_now);
    object_method(scope, performance, "getEntries", empty_array);
    object_method(scope, performance, "getEntriesByType", empty_array);
    object_method(scope, performance, "getEntriesByName", empty_array);
    object_method(scope, performance, "mark", nothing);
    object_method(scope, performance, "measure", nothing);
    performance
}

/// `crypto`: random bytes, and an id, which is all a page is given here.
fn make_crypto<'s>(scope: &PinScope<'s, '_>) -> Local<'s, v8::Object> {
    let crypto = object(scope);
    let _ = crypto.set(
        scope,
        interop::name(scope, "subtle").cast(),
        object(scope).cast(),
    );
    object_method(scope, crypto, "getRandomValues", crypto_random_values);
    object_method(scope, crypto, "randomUUID", crypto_random_uuid);
    crypto
}

/// Build the window's objects and keep them in the world.
pub fn publish(scope: &PinScope<'_, '_>) {
    let (url, user_agent, platform, language, languages, webdriver, viewport) = {
        let world = interop::world(scope);
        (
            world.url.clone(),
            world.user_agent.clone(),
            world.platform.clone(),
            world.language.clone(),
            world.languages.clone(),
            world.webdriver,
            world.viewport,
        )
    };

    let location = make_location(scope, &url);
    let navigator = make_navigator(
        scope,
        &user_agent,
        &platform,
        &language,
        &languages,
        webdriver,
    );
    let console = make_console(scope);
    let screen = record(
        scope,
        [
            ("width", number(scope, f64::from(viewport.0))),
            ("height", number(scope, f64::from(viewport.1))),
            ("availWidth", number(scope, f64::from(viewport.0))),
            ("availHeight", number(scope, f64::from(viewport.1))),
            ("colorDepth", number(scope, 24.0)),
            ("pixelDepth", number(scope, 24.0)),
        ],
    );
    let history = object(scope);
    let _ = history.set(
        scope,
        interop::name(scope, "length").cast(),
        number(scope, 1.0),
    );
    let _ = history.set(
        scope,
        interop::name(scope, "scrollRestoration").cast(),
        string(scope, "auto"),
    );
    let _ = history.set(scope, interop::name(scope, "state").cast(), null(scope));
    for name in ["back", "forward", "go", "pushState", "replaceState"] {
        object_method(scope, history, name, nothing);
    }
    let performance = make_performance(scope);
    let crypto = make_crypto(scope);
    let implementation = object(scope);
    object_method(scope, implementation, "hasFeature", has_feature);

    let mut world = interop::world_mut(scope);
    for (name, made) in [
        ("location", location),
        ("navigator", navigator),
        ("console", console),
        ("screen", screen),
        ("history", history),
        ("performance", performance),
        ("crypto", crypto),
        ("implementation", implementation),
    ] {
        world.set_object(name, Global::new(scope, made));
    }
    claim_console(scope);
}

/// V8 puts its own `console`, for its inspector, on every new context, over
/// the one the template declares. Put ours back on top: it reports to the
/// world, where the engine collects it.
fn claim_console(scope: &PinScope<'_, '_>) {
    let global = interop::window(scope);
    let key = interop::name(scope, "console");
    let _ = global.delete(scope, key.cast());
    let _ = global.set_accessor_with_configuration(
        scope,
        key,
        v8::AccessorConfiguration::new(interop::read(object_get))
            .property_attribute(v8::PropertyAttribute::NONE),
    );
}

// ---- Accessors ----

fn window_document<'s, 'i, 'a, 'r>(
    scope: &mut PinScope<'s, 'i>,
    _name: Local<'a, v8::Name>,
    _args: PropArgs<'a>,
    mut rv: ReturnValue<'r, v8::Value>,
) {
    let key = interop::world(scope).document_node();
    match interop::wrap_node(scope, key) {
        Some(wrapper) => rv.set(wrapper.cast()),
        None => rv.set_null(),
    }
}

/// An accessor for an object the world keeps by the property's own name.
fn object_get<'s, 'i, 'a, 'r>(
    scope: &mut PinScope<'s, 'i>,
    name: Local<'a, v8::Name>,
    _args: PropArgs<'a>,
    mut rv: ReturnValue<'r, v8::Value>,
) {
    let name = name.to_rust_string_lossy(scope);
    match interop::world(scope).object(&name) {
        Some(kept) => rv.set(local(scope, &kept).cast()),
        None => rv.set_null(),
    }
}

fn name_get<'s, 'i, 'a, 'r>(
    scope: &mut PinScope<'s, 'i>,
    _name: Local<'a, v8::Name>,
    _args: PropArgs<'a>,
    mut rv: ReturnValue<'r, v8::Value>,
) {
    rv.set(string(scope, &interop::world(scope).window_name));
}

fn name_set<'s, 'i, 'a>(
    scope: &mut PinScope<'s, 'i>,
    _name: Local<'a, v8::Name>,
    value: Local<'a, Value>,
    _args: PropArgs<'a>,
    _rv: ReturnValue<()>,
) {
    run_setter(scope, |scope| {
        let text = interop::to_string(scope, value)?;
        interop::world_mut(scope).window_name = text;
        Ok(())
    });
}

macro_rules! constant_getter {
    ($name:ident, |$scope:ident| $read:expr) => {
        fn $name<'s, 'i, 'a, 'r>(
            $scope: &mut PinScope<'s, 'i>,
            _name: Local<'a, v8::Name>,
            _args: PropArgs<'a>,
            mut rv: ReturnValue<'r, v8::Value>,
        ) {
            let value: Local<'s, Value> = $read;
            rv.set(value);
        }
    };
}

constant_getter!(viewport_width, |scope| {
    number(scope, f64::from(interop::world(scope).viewport.0))
});
constant_getter!(viewport_height, |scope| {
    number(scope, f64::from(interop::world(scope).viewport.1))
});
constant_getter!(one_get, |scope| number(scope, 1.0));
constant_getter!(zero_get, |scope| number(scope, 0.0));
constant_getter!(false_get, |scope| boolean(scope, false));
constant_getter!(null_get, |scope| null(scope));
constant_getter!(status_get, |scope| string(scope, ""));
constant_getter!(origin_get, |scope| string(
    scope,
    &interop::world(scope).origin()
));
constant_getter!(self_get, |scope| interop::window(scope).cast());
constant_getter!(length_get, |scope| number(
    scope,
    interop::world(scope).frames.children.len() as f64
));

/// The frame that shows this one: its window, as this one may have it, and
/// this window when nothing shows it.
fn parent_get<'s, 'i, 'a, 'r>(
    scope: &mut PinScope<'s, 'i>,
    _name: Local<'a, v8::Name>,
    _args: PropArgs<'a>,
    mut rv: ReturnValue<'r, v8::Value>,
) {
    let shown_by = interop::world(scope).frames.parent;
    let window = match shown_by {
        Some(shown_by) => frames::reach(scope, shown_by.realm),
        None => interop::window(scope),
    };
    rv.set(window.cast());
}

/// The top frame of the page: this window when this is it.
fn top_get<'s, 'i, 'a, 'r>(
    scope: &mut PinScope<'s, 'i>,
    _name: Local<'a, v8::Name>,
    _args: PropArgs<'a>,
    mut rv: ReturnValue<'r, v8::Value>,
) {
    let top = interop::world(scope).frames.top;
    let here = interop::realm(scope);
    let window = match top {
        Some(top) if top != here => frames::reach(scope, top),
        _ => interop::window(scope),
    };
    rv.set(window.cast());
}

/// The `iframe` showing this frame, in the document of the frame that
/// shows it: `null` when the two are of other origins, or nothing does.
fn frame_element_get<'s, 'i, 'a, 'r>(
    scope: &mut PinScope<'s, 'i>,
    _name: Local<'a, v8::Name>,
    _args: PropArgs<'a>,
    mut rv: ReturnValue<'r, v8::Value>,
) {
    let shown_by = interop::world(scope).frames.parent;
    let element = shown_by.and_then(|shown_by| {
        interop::reaches(scope, shown_by.realm)
            .then(|| {
                interop::in_realm(scope, shown_by.realm, |scope| {
                    interop::wrap_node(scope, shown_by.element)
                })
            })
            .flatten()
    });
    match element {
        Some(element) => rv.set(element.cast()),
        None => rv.set_null(),
    }
}

/// `window[n]`: the window of the `n`th frame this one shows.
fn frame_at<'s, 'i, 'a, 'r>(
    scope: &mut PinScope<'s, 'i>,
    index: u32,
    _args: PropArgs<'a>,
    mut rv: ReturnValue<'r, v8::Value>,
) -> v8::Intercepted {
    let Some(frame) = interop::world(scope)
        .frames
        .children
        .get(index as usize)
        .copied()
    else {
        return v8::Intercepted::kNo;
    };
    rv.set(frames::reach(scope, frame.realm).cast());
    v8::Intercepted::kYes
}

/// `window.menu`: the window of the frame of that name, or the elements
/// the page gave it to.
fn element_named<'s, 'i, 'a, 'r>(
    scope: &mut PinScope<'s, 'i>,
    name: Local<'a, v8::Name>,
    _args: PropArgs<'a>,
    mut rv: ReturnValue<'r, v8::Value>,
) -> v8::Intercepted {
    // Nothing of the page is there while the realm is being made.
    if !interop::world(scope).names_elements.get() {
        return v8::Intercepted::kNo;
    }
    let name = name.to_rust_string_lossy(scope);
    let found = if crate::demand::is_rare(&name) {
        crate::demand::global_of(scope, &name)
    } else {
        crate::hooks::named(scope, &name, false)
    };
    match found {
        Some(value) => {
            rv.set(value);
            v8::Intercepted::kYes
        }
        None => v8::Intercepted::kNo,
    }
}

/// Whether there is one of that name, without making anything.
fn named_query<'s, 'i, 'a, 'r>(
    scope: &mut PinScope<'s, 'i>,
    name: Local<'a, v8::Name>,
    _args: PropArgs<'a>,
    mut rv: ReturnValue<'r, v8::Integer>,
) -> v8::Intercepted {
    if !interop::world(scope).names_elements.get() {
        return v8::Intercepted::kNo;
    }
    let name = name.to_rust_string_lossy(scope);
    if !crate::demand::is_rare(&name) && crate::hooks::named(scope, &name, false).is_none() {
        return v8::Intercepted::kNo;
    }
    rv.set_int32(v8::PropertyAttribute::DONT_ENUM.as_u32() as i32);
    v8::Intercepted::kYes
}

/// The names of what is made only when asked for.
fn named_all<'s, 'i, 'r>(
    scope: &mut PinScope<'s, 'i>,
    _args: PropArgs<'s>,
    mut rv: ReturnValue<'r, v8::Array>,
) {
    let names: Vec<_> = crate::demand::rare()
        .map(|name| interop::string(scope, name))
        .collect();
    rv.set(v8::Array::new_with_elements(scope, &names));
}

/// `event` may be written over, as a page's own `var event` does.
fn event_set<'s, 'i, 'a>(
    scope: &mut PinScope<'s, 'i>,
    name: Local<'a, v8::Name>,
    value: Local<'a, Value>,
    _args: PropArgs<'a>,
    _rv: ReturnValue<()>,
) {
    let global = interop::window(scope);
    let name = interop::name(scope, &name.to_rust_string_lossy(scope));
    let value = Local::new(scope, value);
    let _ = global.define_own_property(scope, name, value, v8::PropertyAttribute::NONE);
}

// ---- Timers ----

/// The callback a timer takes: a function, or source text to run as one.
fn timer_callback<'s>(
    scope: &mut PinScope<'s, '_>,
    args: &Args<'s>,
) -> Result<Option<Global<v8::Function>>, Thrown> {
    let value = args.get(0);
    if value.is_string() {
        let source = value.to_rust_string_lossy(scope);
        return Ok(crate::events::compile_function(scope, &source, ""));
    }
    interop::optional_function_arg(scope, args, 0)
}

/// Register a timer from the arguments of `setTimeout` and its kind. The
/// callback is argument `callback_at`; everything after the delay goes to
/// the callback.
fn schedule<'s>(
    scope: &mut PinScope<'s, '_>,
    args: &Args<'s>,
    callback_at: i32,
    default_delay: f64,
    every: bool,
    frame: bool,
) -> Result<f64, Thrown> {
    let Some(callback) = timer_callback(scope, args)? else {
        return Ok(f64::NAN);
    };
    let delay = interop::number_arg(scope, args, callback_at + 1, default_delay)?;
    let extra: Vec<Global<Value>> = (callback_at + 2..args.length())
        .map(|index| Global::new(scope, args.get(index)))
        .collect();
    let delay = if every { delay.max(4.0) } else { delay };
    let id =
        interop::world_mut(scope).add_timer(callback, extra, delay, every.then_some(delay), frame);
    Ok(f64::from(id))
}

fn set_timeout<'s, 'i>(scope: &mut PinScope<'s, 'i>, args: Args<'s>, mut rv: Rv<'s>) {
    run(scope, &mut rv, |scope| {
        let id = schedule(scope, &args, 0, 0.0, false, false)?;
        Ok(number(scope, id))
    });
}

fn set_interval<'s, 'i>(scope: &mut PinScope<'s, 'i>, args: Args<'s>, mut rv: Rv<'s>) {
    run(scope, &mut rv, |scope| {
        let id = schedule(scope, &args, 0, 0.0, true, false)?;
        Ok(number(scope, id))
    });
}

fn request_animation_frame<'s, 'i>(scope: &mut PinScope<'s, 'i>, args: Args<'s>, mut rv: Rv<'s>) {
    run(scope, &mut rv, |scope| {
        let id = schedule(scope, &args, 0, 16.0, false, true)?;
        Ok(number(scope, id))
    });
}

fn request_idle_callback<'s, 'i>(scope: &mut PinScope<'s, 'i>, args: Args<'s>, mut rv: Rv<'s>) {
    run(scope, &mut rv, |scope| {
        let id = schedule(scope, &args, 0, 1.0, false, false)?;
        Ok(number(scope, id))
    });
}

/// `postMessage(message, targetOrigin)`: a copy of the message to the
/// window it was called on, delivered as a `message` event when that
/// frame's tasks next run.
fn post_message<'s, 'i>(scope: &mut PinScope<'s, 'i>, args: Args<'s>, mut rv: Rv<'s>) {
    let from = interop::caller(scope);
    let to = interop::owner(scope, args.this()).unwrap_or(from);
    let _ = frames::post(scope, from, to, args.get(0), args.get(1));
    rv.set(interop::undefined(scope));
}

fn clear_timer<'s, 'i>(scope: &mut PinScope<'s, 'i>, args: Args<'s>, mut rv: Rv<'s>) {
    run(scope, &mut rv, |scope| {
        let id = interop::number_arg(scope, &args, 0, 0.0)?;
        if id >= 0.0 {
            let _ = interop::world_mut(scope).clear_timer(id as u32);
        }
        Ok(interop::undefined(scope))
    });
}

// ---- console ----

/// Build the `console` object: one native function per method, told its
/// level through its data.
fn make_console<'s>(scope: &PinScope<'s, '_>) -> Local<'s, v8::Object> {
    let console = object(scope);
    let methods: [(&str, Level); 14] = [
        ("log", Level::Log),
        ("info", Level::Info),
        ("warn", Level::Warn),
        ("error", Level::Error),
        ("debug", Level::Debug),
        ("trace", Level::Debug),
        ("dir", Level::Log),
        ("dirxml", Level::Log),
        ("group", Level::Info),
        ("groupCollapsed", Level::Info),
        ("groupEnd", Level::Info),
        ("table", Level::Log),
        ("assert", Level::Error),
        ("count", Level::Log),
    ];
    for (name, level) in methods {
        let data = v8::Integer::new_from_unsigned(scope, level as u32).cast::<Value>();
        let function = v8::FunctionTemplate::builder(interop::called(console_write))
            .data(data)
            .build(scope)
            .get_function(scope)
            .expect("function");
        let _ = console.define_own_property(
            scope,
            interop::name(scope, name),
            function.cast(),
            v8::PropertyAttribute::NONE,
        );
    }
    for name in [
        "clear",
        "time",
        "timeEnd",
        "timeStamp",
        "profile",
        "profileEnd",
    ] {
        object_method(scope, console, name, nothing);
    }
    console
}

fn console_write<'s, 'i>(scope: &mut PinScope<'s, 'i>, args: Args<'s>, mut rv: Rv<'s>) {
    let level = match args.data().uint32_value(scope).unwrap_or_default() {
        1 => Level::Info,
        2 => Level::Warn,
        3 => Level::Error,
        4 => Level::Debug,
        _ => Level::Log,
    };
    let text = interop::format_args(scope, &args, 0);
    interop::world_mut(scope).log(level, text);
    rv.set(interop::undefined(scope));
}

// ---- navigator and location ----

fn make_navigator<'s>(
    scope: &PinScope<'s, '_>,
    user_agent: &str,
    platform: &str,
    language: &str,
    languages: &[String],
    webdriver: bool,
) -> Local<'s, v8::Object> {
    let app_version = user_agent
        .strip_prefix("Mozilla/")
        .unwrap_or(user_agent)
        .to_owned();
    let languages: Vec<_> = languages.iter().map(|value| string(scope, value)).collect();
    let languages = array(scope, languages);
    // A page reads the list and cannot change it.
    let _ = languages.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
    let navigator = record(
        scope,
        [
            ("userAgent", string(scope, user_agent)),
            ("appCodeName", string(scope, "Mozilla")),
            ("appName", string(scope, "Netscape")),
            ("appVersion", string(scope, &app_version)),
            ("platform", string(scope, platform)),
            ("product", string(scope, "Gecko")),
            ("productSub", string(scope, "20030107")),
            ("vendor", string(scope, "")),
            ("vendorSub", string(scope, "")),
            ("language", string(scope, language)),
            ("languages", languages.cast()),
            ("onLine", boolean(scope, true)),
            ("webdriver", boolean(scope, webdriver)),
            ("hardwareConcurrency", number(scope, 8.0)),
            ("deviceMemory", number(scope, 8.0)),
            ("maxTouchPoints", number(scope, 0.0)),
            ("cookieEnabled", boolean(scope, true)),
            ("doNotTrack", null(scope)),
        ],
    );
    object_method(scope, navigator, "javaEnabled", false_method);
    object_method(scope, navigator, "sendBeacon", true_method);
    object_method(scope, navigator, "getGamepads", empty_array);
    object_method(scope, navigator, "vibrate", false_method);
    navigator
}

/// `location` for `url`: its parts as read-only properties, with the
/// navigators doing nothing.
fn make_location<'s>(scope: &PinScope<'s, '_>, url: &str) -> Local<'s, v8::Object> {
    let parsed = url::Url::parse(url).ok();
    let part = |read: fn(&url::Url) -> String| parsed.as_ref().map(read).unwrap_or_default();
    let location = record(
        scope,
        [
            ("href", string(scope, url)),
            (
                "protocol",
                string(scope, &part(|url| url.scheme().to_owned() + ":")),
            ),
            (
                "host",
                string(
                    scope,
                    &part(|url| url[Position::BeforeHost..Position::AfterPort].to_owned()),
                ),
            ),
            (
                "hostname",
                string(
                    scope,
                    &part(|url| url.host_str().unwrap_or_default().to_owned()),
                ),
            ),
            (
                "port",
                string(
                    scope,
                    &part(|url| url.port().map_or_else(String::new, |port| port.to_string())),
                ),
            ),
            (
                "pathname",
                string(scope, &part(|url| url.path().to_owned())),
            ),
            (
                "search",
                string(
                    scope,
                    &part(|url| {
                        url.query()
                            .map_or_else(String::new, |query| format!("?{query}"))
                    }),
                ),
            ),
            (
                "hash",
                string(
                    scope,
                    &part(|url| {
                        url.fragment()
                            .map_or_else(String::new, |fragment| format!("#{fragment}"))
                    }),
                ),
            ),
            (
                "origin",
                string(scope, &part(|url| url.origin().ascii_serialization())),
            ),
        ],
    );
    object_method(scope, location, "toString", location_to_string);
    for name in ["assign", "replace", "reload"] {
        object_method(scope, location, name, nothing);
    }
    location
}

fn location_to_string<'s, 'i>(scope: &mut PinScope<'s, 'i>, _args: Args<'s>, mut rv: Rv<'s>) {
    rv.set(string(scope, &interop::world(scope).url));
}

// ---- Odds and ends ----

fn get_computed_style<'s, 'i>(scope: &mut PinScope<'s, 'i>, args: Args<'s>, mut rv: Rv<'s>) {
    run(scope, &mut rv, |scope| {
        let node = interop::node_arg(scope, &args, 0)?;
        // A pseudo-element has no style here.
        let pseudo = args.get(1).to_rust_string_lossy(scope).contains(':');
        let key = interop::world_mut(scope)
            .platform_objects
            .computed((!pseudo).then_some(node));
        let style = interop::wrap_platform(scope, key, Interface::CssStyleDeclaration)
            .ok_or_else(|| interop::throw(scope, "The style is not to be had"))?;
        Ok(style.cast())
    });
}

fn alert<'s, 'i>(scope: &mut PinScope<'s, 'i>, args: Args<'s>, mut rv: Rv<'s>) {
    run(scope, &mut rv, |scope| {
        let text = interop::format_args(scope, &args, 0);
        interop::world_mut(scope).log(Level::Log, format!("alert: {text}"));
        Ok(interop::undefined(scope))
    });
}

fn confirm<'s, 'i>(scope: &mut PinScope<'s, 'i>, _args: Args<'s>, mut rv: Rv<'s>) {
    rv.set(boolean(scope, false));
}

fn prompt<'s, 'i>(_scope: &mut PinScope<'s, 'i>, _args: Args<'s>, mut rv: Rv<'s>) {
    rv.set_null();
}

fn queue_microtask<'s, 'i>(scope: &mut PinScope<'s, 'i>, args: Args<'s>, mut rv: Rv<'s>) {
    run(scope, &mut rv, |scope| {
        let function = interop::optional_function_arg(scope, &args, 0)?
            .ok_or_else(|| interop::throw(scope, "argument 1 is not a function"))?;
        let function = local(scope, &function);
        scope.enqueue_microtask(function);
        Ok(interop::undefined(scope))
    });
}

fn performance_time_origin<'s, 'i, 'a, 'r>(
    scope: &mut PinScope<'s, 'i>,
    _name: Local<'a, v8::Name>,
    _args: PropArgs<'a>,
    mut rv: ReturnValue<'r, v8::Value>,
) {
    rv.set(number(scope, interop::world(scope).time_origin()));
}

fn performance_now<'s, 'i>(scope: &mut PinScope<'s, 'i>, _args: Args<'s>, mut rv: Rv<'s>) {
    rv.set(number(scope, interop::world(scope).now()));
}

fn has_feature<'s, 'i>(scope: &mut PinScope<'s, 'i>, _args: Args<'s>, mut rv: Rv<'s>) {
    rv.set(boolean(scope, true));
}

fn true_method<'s, 'i>(scope: &mut PinScope<'s, 'i>, _args: Args<'s>, mut rv: Rv<'s>) {
    rv.set(boolean(scope, true));
}

fn false_method<'s, 'i>(scope: &mut PinScope<'s, 'i>, _args: Args<'s>, mut rv: Rv<'s>) {
    rv.set(boolean(scope, false));
}

fn empty_array<'s, 'i>(scope: &mut PinScope<'s, 'i>, _args: Args<'s>, mut rv: Rv<'s>) {
    rv.set(v8::Array::new(scope, 0).cast());
}

fn null_method<'s, 'i>(_scope: &mut PinScope<'s, 'i>, _args: Args<'s>, mut rv: Rv<'s>) {
    rv.set_null();
}

fn nothing<'s, 'i>(scope: &mut PinScope<'s, 'i>, _args: Args<'s>, mut rv: Rv<'s>) {
    rv.set(interop::undefined(scope));
}

// ---- base64 ----

fn btoa<'s, 'i>(scope: &mut PinScope<'s, 'i>, args: Args<'s>, mut rv: Rv<'s>) {
    use base64::{Engine, engine::general_purpose::STANDARD};
    run(scope, &mut rv, |scope| {
        let text = interop::string_arg(scope, &args, 0)?;
        let bytes = text
            .chars()
            .map(u8::try_from)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| {
                crate::dom_exception::throw(
                    scope,
                    "InvalidCharacterError",
                    "the string to encode holds characters outside Latin-1",
                )
            })?;
        Ok(string(scope, &STANDARD.encode(bytes)))
    });
}

fn atob<'s, 'i>(scope: &mut PinScope<'s, 'i>, args: Args<'s>, mut rv: Rv<'s>) {
    use base64::{
        Engine,
        engine::{
            DecodePaddingMode,
            general_purpose::{GeneralPurpose, GeneralPurposeConfig},
        },
    };
    run(scope, &mut rv, |scope| {
        let mut text = interop::string_arg(scope, &args, 0)?;
        text.retain(|ch| !ch.is_ascii_whitespace());
        let engine = GeneralPurpose::new(
            &base64::alphabet::STANDARD,
            GeneralPurposeConfig::new()
                .with_decode_padding_mode(DecodePaddingMode::Indifferent)
                .with_decode_allow_trailing_bits(true),
        );
        let bytes = engine.decode(&text).map_err(|_| {
            crate::dom_exception::throw(scope, "InvalidCharacterError", "Invalid base64 data")
        })?;
        Ok(
            v8::String::new_from_one_byte(scope, &bytes, v8::NewStringType::Normal)
                .ok_or(Thrown)?
                .cast(),
        )
    });
}

// ---- crypto ----
fn crypto_random_values<'s, 'i>(scope: &mut PinScope<'s, 'i>, args: Args<'s>, mut rv: Rv<'s>) {
    use ring::rand::{SecureRandom, SystemRandom};
    run(scope, &mut rv, |scope| {
        let value = args.get(0);
        if !(value.is_int8_array()
            || value.is_uint8_array()
            || value.is_uint8_clamped_array()
            || value.is_int16_array()
            || value.is_uint16_array()
            || value.is_int32_array()
            || value.is_uint32_array()
            || value.is_big_int64_array()
            || value.is_big_uint64_array())
        {
            return Err(crate::dom_exception::throw(
                scope,
                "TypeMismatchError",
                "Expected an integer typed array",
            ));
        }
        let view = v8::Local::<v8::ArrayBufferView>::try_from(value)
            .map_err(|_| interop::illegal(scope))?;
        let length = view.byte_length();
        if length > 65536 {
            return Err(crate::dom_exception::throw(
                scope,
                "QuotaExceededError",
                "At most 65536 bytes",
            ));
        }
        let store = view
            .get_backing_store()
            .ok_or_else(|| interop::illegal(scope))?;
        let start = view.byte_offset();
        let dest = store
            .get(start..start + length)
            .ok_or_else(|| interop::illegal(scope))?;
        let mut bytes = vec![0; length];
        SystemRandom::new()
            .fill(&mut bytes)
            .map_err(|_| interop::throw(scope, "Random source unavailable"))?;
        for (cell, byte) in dest.iter().zip(bytes) {
            cell.set(byte);
        }
        Ok(value)
    });
}

fn crypto_random_uuid<'s, 'i>(scope: &mut PinScope<'s, 'i>, _args: Args<'s>, mut rv: Rv<'s>) {
    use ring::rand::{SecureRandom, SystemRandom};
    let mut bytes = [0; 16];
    if SystemRandom::new().fill(&mut bytes).is_err() {
        let _ = interop::throw(scope, "Random source unavailable");
        return;
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    let uuid = format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    );
    rv.set(string(scope, &uuid));
}
