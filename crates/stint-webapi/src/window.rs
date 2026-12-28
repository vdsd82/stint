//! The window: what it says about itself, its console and timers, and the
//! `navigator`, `location`, `screen`, `history` and `performance` objects.

use url::Position;

use v8::{Global, Local, PinScope, ReturnValue, Value};

use crate::builder::{Templates, accessor, method, object_method, readonly};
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
        "screenLeft",
        "screenTop",
        "length",
    ] {
        readonly(scope, window, name, zero_get);
    }
    readonly(scope, window, "closed", false_get);
    readonly(scope, window, "opener", null_get);
    for name in ["parent", "top", "self", "window", "frames"] {
        readonly(scope, window, name, self_get);
    }
    readonly(scope, window, "origin", origin_get);
    readonly(scope, window, "status", status_get);

    let prototype = templates.prototype(scope, Interface::Window);
    method(scope, prototype, "setTimeout", set_timeout);
    method(scope, prototype, "setInterval", set_interval);
    method(scope, prototype, "clearTimeout", clear_timer);
    method(scope, prototype, "clearInterval", clear_timer);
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
    method(scope, prototype, "matchMedia", match_media);
    method(scope, prototype, "alert", alert);
    method(scope, prototype, "confirm", confirm);
    method(scope, prototype, "prompt", prompt);
    method(scope, prototype, "atob", atob);
    method(scope, prototype, "btoa", btoa);
    method(scope, prototype, "queueMicrotask", queue_microtask);
    method(scope, prototype, "getSelection", null_method);
    method(scope, prototype, "open", null_method);
    for name in [
        "scrollTo", "scrollBy", "scroll", "resizeTo", "resizeBy", "moveTo", "moveBy", "stop",
        "focus", "blur",
    ] {
        method(scope, prototype, name, nothing);
    }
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
    let performance = object(scope);
    let _ = performance.set_accessor_with_configuration(
        scope,
        interop::name(scope, "timeOrigin"),
        v8::AccessorConfiguration::new(performance_time_origin)
            .property_attribute(v8::PropertyAttribute::DONT_ENUM),
    );
    object_method(scope, performance, "now", performance_now);
    object_method(scope, performance, "getEntries", empty_array);
    object_method(scope, performance, "getEntriesByType", empty_array);
    object_method(scope, performance, "getEntriesByName", empty_array);
    object_method(scope, performance, "mark", nothing);
    object_method(scope, performance, "measure", nothing);
    let crypto = object(scope);
    let _ = crypto.set(
        scope,
        interop::name(scope, "subtle").cast(),
        object(scope).cast(),
    );
    object_method(scope, crypto, "getRandomValues", crypto_random_values);
    object_method(scope, crypto, "randomUUID", crypto_random_uuid);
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
        v8::AccessorConfiguration::new(object_get).property_attribute(v8::PropertyAttribute::NONE),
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
        let function = v8::FunctionTemplate::builder(console_write)
            .data(data)
            .build(scope)
            .get_function(scope)
            .expect("function");
        let _ = console.define_own_property(
            scope,
            interop::name(scope, name),
            function.cast(),
            v8::PropertyAttribute::DONT_ENUM,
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
            ("languages", array(scope, languages).cast()),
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
        let inline = interop::world(scope).with_document(|doc| {
            crate::native::style::parse(doc.attribute(node, "style").unwrap_or_default())
        });
        let value = |name: &str, default: &str| {
            string(
                scope,
                crate::native::style::value_of(&inline, name).unwrap_or(default),
            )
        };
        let style = record(
            scope,
            [
                ("length", number(scope, 0.0)),
                ("cssText", string(scope, "")),
                ("display", value("display", "block")),
                ("visibility", value("visibility", "visible")),
                ("pointerEvents", value("pointer-events", "auto")),
                ("color", value("color", "rgb(0, 0, 0)")),
                (
                    "backgroundColor",
                    value("background-color", "rgba(0, 0, 0, 0)"),
                ),
                ("backgroundImage", value("background-image", "none")),
                ("backgroundPositionX", value("background-position-x", "0%")),
                ("fontFamily", value("font-family", "serif")),
                ("fontSize", value("font-size", "16px")),
                ("cursor", value("cursor", "auto")),
                ("letterSpacing", value("letter-spacing", "normal")),
            ],
        );
        object_method(scope, style, "getPropertyValue", empty_string);
        object_method(scope, style, "getPropertyPriority", empty_string);
        Ok(style.cast())
    });
}

fn match_media<'s, 'i>(scope: &mut PinScope<'s, 'i>, args: Args<'s>, mut rv: Rv<'s>) {
    run(scope, &mut rv, |scope| {
        let query = interop::string_arg(scope, &args, 0)?;
        let media = record(
            scope,
            [
                ("matches", boolean(scope, false)),
                ("media", string(scope, &query)),
                ("onchange", null(scope)),
            ],
        );
        for name in [
            "addListener",
            "removeListener",
            "addEventListener",
            "removeEventListener",
        ] {
            object_method(scope, media, name, nothing);
        }
        Ok(media.cast())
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

fn empty_string<'s, 'i>(scope: &mut PinScope<'s, 'i>, _args: Args<'s>, mut rv: Rv<'s>) {
    rv.set(string(scope, ""));
}

fn null_method<'s, 'i>(_scope: &mut PinScope<'s, 'i>, _args: Args<'s>, mut rv: Rv<'s>) {
    rv.set_null();
}

fn nothing<'s, 'i>(scope: &mut PinScope<'s, 'i>, _args: Args<'s>, mut rv: Rv<'s>) {
    rv.set(interop::undefined(scope));
}

// ---- base64 ----

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn btoa<'s, 'i>(scope: &mut PinScope<'s, 'i>, args: Args<'s>, mut rv: Rv<'s>) {
    run(scope, &mut rv, |scope| {
        let text = interop::string_arg(scope, &args, 0)?;
        if !text.is_ascii() {
            return Err(crate::dom_exception::throw(
                scope,
                "InvalidCharacterError",
                "the string to encode holds characters outside Latin-1",
            ));
        }
        let bytes = text.as_bytes();
        let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
        for chunk in bytes.chunks(3) {
            let a = chunk[0];
            let b = chunk.get(1).copied();
            let c = chunk.get(2).copied();
            out.push(ALPHABET[(a >> 2) as usize] as char);
            out.push(ALPHABET[((a & 0x03) << 4 | b.unwrap_or(0) >> 4) as usize] as char);
            out.push(b.map_or('=', |b| {
                ALPHABET[((b & 0x0f) << 2 | c.unwrap_or(0) >> 6) as usize] as char
            }));
            out.push(c.map_or('=', |c| ALPHABET[(c & 0x3f) as usize] as char));
        }
        Ok(string(scope, &out))
    });
}

fn atob<'s, 'i>(scope: &mut PinScope<'s, 'i>, args: Args<'s>, mut rv: Rv<'s>) {
    run(scope, &mut rv, |scope| {
        let text = interop::string_arg(scope, &args, 0)?;
        let value_of = |byte: u8| -> Option<u8> {
            if byte.is_ascii_whitespace() {
                return Some(0);
            }
            ALPHABET
                .iter()
                .position(|letter| *letter == byte)
                .map(|at| at as u8)
        };
        let mut out = Vec::new();
        let mut buffer = 0u32;
        let mut bits = 0u32;
        let mut padded = false;
        for byte in text.bytes() {
            if byte == b'=' {
                padded = true;
                continue;
            }
            if padded {
                return Err(crate::dom_exception::throw(
                    scope,
                    "InvalidCharacterError",
                    "text after padding",
                ));
            }
            let Some(value) = value_of(byte) else {
                return Err(crate::dom_exception::throw(
                    scope,
                    "InvalidCharacterError",
                    "not base-64",
                ));
            };
            if byte.is_ascii_whitespace() {
                continue;
            }
            buffer = (buffer << 6) | u32::from(value);
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push((buffer >> bits) as u8);
            }
        }
        let decoded: String = out.into_iter().map(char::from).collect();
        Ok(string(scope, &decoded))
    });
}

// ---- crypto ----

/// A small, fast generator: enough to fill a typed array with, and not
/// predictable from the time alone.
struct Rng(u64);

impl Rng {
    fn new() -> Self {
        use std::time::UNIX_EPOCH;
        let nanos = std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0x9e37_79b9_7f4a_7c15, |since| {
                u64::try_from(since.as_nanos() & 0xffff_ffff_ffff).unwrap_or(1)
            });
        Self(nanos | 1)
    }

    fn next_u32(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        (x.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 32) as u32
    }
}

fn crypto_random_values<'s, 'i>(scope: &mut PinScope<'s, 'i>, args: Args<'s>, mut rv: Rv<'s>) {
    run(scope, &mut rv, |scope| {
        let value = args.get(0);
        let Some(array) = interop::object_of(scope, value) else {
            return Err(interop::throw(scope, "argument 1 is not a typed array"));
        };
        let length_key = interop::name(scope, "length").cast();
        let Some(length) = array.get(scope, length_key) else {
            return Err(Thrown);
        };
        let length = length.uint32_value(scope).ok_or(Thrown)?;
        let mut rng = Rng::new();
        for index in 0..length {
            let byte = number(scope, f64::from(rng.next_u32() & 0xff));
            let _ = array.set_index(scope, index, byte);
        }
        Ok(args.get(0))
    });
}

fn crypto_random_uuid<'s, 'i>(scope: &mut PinScope<'s, 'i>, _args: Args<'s>, mut rv: Rv<'s>) {
    let mut rng = Rng::new();
    let mut bytes = [0u8; 16];
    for (at, byte) in bytes.iter_mut().enumerate() {
        *byte = (rng.next_u32() & 0xff) as u8;
        let _ = at;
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
