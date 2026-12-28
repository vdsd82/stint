//! `EventTarget`, the event interfaces, and dispatch.
//!
//! Dispatch comes in two halves. First the plan: the path from the window
//! down to the target, and copies of the listeners at each step. Then the
//! run, during which the world is only ever borrowed between two calls
//! into JavaScript, because a listener may change anything.

use stint_dom::NodeKey;
use stint_js::wrappers::WrapperTable;
use v8::{FunctionTemplate, Global, Local, PinScope, ReturnValue, Value};

use crate::builder::{Templates, accessor, accessor_on, method, readonly_on};
use crate::interop::{
    self, Args, EVENT, PropArgs, Rv, Thrown, boolean, local, null, number, run, run_setter, string,
    world, world_mut, wrap_event, wrap_target,
};
use crate::world::{EventData, Input, Interface, Level, Listen, Listener, Target};

/// The events every target has an `on*` property for.
pub const HANDLED: [&str; 51] = [
    "abort",
    "auxclick",
    "blur",
    "change",
    "click",
    "close",
    "contextmenu",
    "copy",
    "cut",
    "dblclick",
    "drag",
    "dragend",
    "dragenter",
    "dragleave",
    "dragover",
    "dragstart",
    "drop",
    "error",
    "focus",
    "focusin",
    "focusout",
    "fullscreenchange",
    "hashchange",
    "input",
    "invalid",
    "keydown",
    "keypress",
    "keyup",
    "load",
    "message",
    "mousedown",
    "mouseenter",
    "mouseleave",
    "mousemove",
    "mouseout",
    "mouseover",
    "mouseup",
    "pagehide",
    "pageshow",
    "paste",
    "popstate",
    "reset",
    "resize",
    "scroll",
    "search",
    "select",
    "storage",
    "submit",
    "toggle",
    "unload",
    "wheel",
];

/// Fill in the event interfaces.
pub fn install(scope: &PinScope<'_, '_, ()>, templates: &Templates<'_>) {
    let target = templates.prototype(scope, Interface::EventTarget);
    method(scope, target, "addEventListener", add_event_listener);
    method(scope, target, "removeEventListener", remove_event_listener);
    method(scope, target, "dispatchEvent", dispatch_event);

    // The window has an `on*` property per event, as HTML's
    // `GlobalEventHandlers` gives it, on its own instance. An element's
    // and a document's are bound from the Web IDL.
    let window = templates.instance(scope, Interface::Window);
    for kind in HANDLED {
        let name = format!("on{kind}");
        accessor(scope, window, &name, on_getter, window_on_setter);
    }

    readonly_on(scope, templates, Interface::Event, "type", event_type);
    readonly_on(scope, templates, Interface::Event, "target", event_target);
    readonly_on(
        scope,
        templates,
        Interface::Event,
        "srcElement",
        event_target,
    );
    readonly_on(
        scope,
        templates,
        Interface::Event,
        "currentTarget",
        event_current_target,
    );
    readonly_on(
        scope,
        templates,
        Interface::Event,
        "eventPhase",
        event_phase,
    );
    readonly_on(scope, templates, Interface::Event, "bubbles", event_bubbles);
    readonly_on(
        scope,
        templates,
        Interface::Event,
        "cancelable",
        event_cancelable,
    );
    readonly_on(
        scope,
        templates,
        Interface::Event,
        "defaultPrevented",
        event_default_prevented,
    );
    readonly_on(
        scope,
        templates,
        Interface::Event,
        "timeStamp",
        event_time_stamp,
    );
    readonly_on(
        scope,
        templates,
        Interface::Event,
        "isTrusted",
        event_is_trusted,
    );
    readonly_on(
        scope,
        templates,
        Interface::Event,
        "composed",
        event_composed,
    );
    accessor_on(
        scope,
        templates,
        Interface::Event,
        "cancelBubble",
        cancel_bubble_get,
        cancel_bubble_set,
    );
    accessor_on(
        scope,
        templates,
        Interface::Event,
        "returnValue",
        return_value_get,
        return_value_set,
    );
    let prototype = templates.prototype(scope, Interface::Event);
    method(scope, prototype, "preventDefault", prevent_default);
    method(scope, prototype, "stopPropagation", stop_propagation);
    method(
        scope,
        prototype,
        "stopImmediatePropagation",
        stop_immediate_propagation,
    );
    method(scope, prototype, "composedPath", composed_path);
    method(scope, prototype, "initEvent", init_event);

    readonly_on(
        scope,
        templates,
        Interface::CustomEvent,
        "detail",
        custom_detail,
    );

    readonly_on(scope, templates, Interface::UiEvent, "detail", input_detail);
    readonly_on(scope, templates, Interface::UiEvent, "view", input_view);

    readonly_on(
        scope,
        templates,
        Interface::MouseEvent,
        "button",
        mouse_button,
    );
    readonly_on(
        scope,
        templates,
        Interface::MouseEvent,
        "buttons",
        mouse_buttons,
    );
    readonly_on(
        scope,
        templates,
        Interface::MouseEvent,
        "clientX",
        mouse_client_x,
    );
    readonly_on(
        scope,
        templates,
        Interface::MouseEvent,
        "clientY",
        mouse_client_y,
    );
    readonly_on(scope, templates, Interface::MouseEvent, "x", mouse_client_x);
    readonly_on(scope, templates, Interface::MouseEvent, "y", mouse_client_y);
    readonly_on(
        scope,
        templates,
        Interface::MouseEvent,
        "offsetX",
        mouse_client_x,
    );
    readonly_on(
        scope,
        templates,
        Interface::MouseEvent,
        "offsetY",
        mouse_client_y,
    );
    readonly_on(
        scope,
        templates,
        Interface::MouseEvent,
        "pageX",
        mouse_client_x,
    );
    readonly_on(
        scope,
        templates,
        Interface::MouseEvent,
        "pageY",
        mouse_client_y,
    );
    readonly_on(
        scope,
        templates,
        Interface::MouseEvent,
        "screenX",
        mouse_screen_x,
    );
    readonly_on(
        scope,
        templates,
        Interface::MouseEvent,
        "screenY",
        mouse_screen_y,
    );
    readonly_on(
        scope,
        templates,
        Interface::MouseEvent,
        "altKey",
        input_alt_key,
    );
    readonly_on(
        scope,
        templates,
        Interface::MouseEvent,
        "ctrlKey",
        input_ctrl_key,
    );
    readonly_on(
        scope,
        templates,
        Interface::MouseEvent,
        "metaKey",
        input_meta_key,
    );
    readonly_on(
        scope,
        templates,
        Interface::MouseEvent,
        "shiftKey",
        input_shift_key,
    );
    readonly_on(
        scope,
        templates,
        Interface::MouseEvent,
        "which",
        mouse_which,
    );
    readonly_on(
        scope,
        templates,
        Interface::MouseEvent,
        "relatedTarget",
        mouse_related_target,
    );

    readonly_on(scope, templates, Interface::KeyboardEvent, "key", key_key);
    readonly_on(scope, templates, Interface::KeyboardEvent, "code", key_code);
    readonly_on(
        scope,
        templates,
        Interface::KeyboardEvent,
        "keyCode",
        key_key_code,
    );
    readonly_on(
        scope,
        templates,
        Interface::KeyboardEvent,
        "which",
        key_key_code,
    );
    readonly_on(
        scope,
        templates,
        Interface::KeyboardEvent,
        "altKey",
        input_alt_key,
    );
    readonly_on(
        scope,
        templates,
        Interface::KeyboardEvent,
        "ctrlKey",
        input_ctrl_key,
    );
    readonly_on(
        scope,
        templates,
        Interface::KeyboardEvent,
        "metaKey",
        input_meta_key,
    );
    readonly_on(
        scope,
        templates,
        Interface::KeyboardEvent,
        "shiftKey",
        input_shift_key,
    );
    readonly_on(
        scope,
        templates,
        Interface::KeyboardEvent,
        "repeat",
        key_repeat,
    );
    readonly_on(
        scope,
        templates,
        Interface::KeyboardEvent,
        "location",
        key_location,
    );
}

// ---- Constructible interfaces ----

/// The template of an interface JavaScript may build with `new`: its
/// constructor callback, told which interface it builds through its data.
pub fn constructor_template<'s>(
    scope: &PinScope<'s, '_, ()>,
    interface: Interface,
) -> Local<'s, FunctionTemplate> {
    let data = v8::Integer::new_from_unsigned(scope, interface.index() as u32).cast::<Value>();
    v8::FunctionTemplate::builder(construct)
        .data(data)
        .build(scope)
}

fn construct<'s, 'i>(scope: &mut PinScope<'s, 'i>, args: Args<'s>, mut rv: Rv<'s>) {
    let Some(interface) = Interface::ALL
        .get(args.data().uint32_value(scope).unwrap_or_default() as usize)
        .copied()
    else {
        return;
    };
    run(scope, &mut rv, |scope| {
        if !args.is_construct_call() {
            return Err(interop::throw(
                scope,
                format!("{} must be called with new", interface.name()),
            ));
        }
        let kind = interop::string_arg(scope, &args, 0)?;
        let bubbles = interop::option_flag(scope, &args, 1, "bubbles")?;
        let cancelable = interop::option_flag(scope, &args, 1, "cancelable")?;
        let mut input = Input::default();
        if interface != Interface::Event && interface != Interface::CustomEvent {
            input.detail = interop::option_number(scope, &args, 1, "detail")?.unwrap_or(0.0) as i32;
        }
        if interface == Interface::MouseEvent {
            fill_mouse(scope, &args, &mut input)?;
        }
        if interface == Interface::KeyboardEvent {
            fill_keyboard(scope, &args, &mut input)?;
        }
        let mut data = EventData::new(interface, kind, bubbles, cancelable, world(scope).now());
        data.input = input;
        let key = world_mut(scope).new_event(data);
        if interface == Interface::CustomEvent {
            let detail = interop::option_value(scope, &args, 1, "detail");
            if let Some(event) = world_mut(scope).event_mut(key) {
                event.detail = detail.map(|detail| Global::new(scope, detail));
            }
        }
        let this = args.this();
        if !interop::store(this, scope, EVENT, key) {
            return Err(interop::throw(scope, "could not build the event"));
        }
        WrapperTable::<interop::Tagged>::track(scope, (EVENT, key), this);
        Ok(this.cast())
    });
}

fn fill_mouse<'s>(
    scope: &PinScope<'s, '_>,
    args: &Args<'s>,
    input: &mut Input,
) -> Result<(), Thrown> {
    input.screen_x = interop::option_number(scope, args, 1, "screenX")?.unwrap_or(0.0);
    input.screen_y = interop::option_number(scope, args, 1, "screenY")?.unwrap_or(0.0);
    input.client_x = interop::option_number(scope, args, 1, "clientX")?.unwrap_or(0.0);
    input.client_y = interop::option_number(scope, args, 1, "clientY")?.unwrap_or(0.0);
    input.button = interop::option_number(scope, args, 1, "button")?.unwrap_or(0.0) as i32;
    input.buttons = interop::option_number(scope, args, 1, "buttons")?.unwrap_or(0.0) as u32;
    input.ctrl_key = interop::option_flag(scope, args, 1, "ctrlKey")?;
    input.shift_key = interop::option_flag(scope, args, 1, "shiftKey")?;
    input.alt_key = interop::option_flag(scope, args, 1, "altKey")?;
    input.meta_key = interop::option_flag(scope, args, 1, "metaKey")?;
    Ok(())
}

fn fill_keyboard<'s>(
    scope: &PinScope<'s, '_>,
    args: &Args<'s>,
    input: &mut Input,
) -> Result<(), Thrown> {
    input.key = interop::option_string(scope, args, 1, "key")?.unwrap_or_default();
    input.code = interop::option_string(scope, args, 1, "code")?.unwrap_or_default();
    input.key_code = interop::option_number(scope, args, 1, "keyCode")?.unwrap_or(0.0) as u32;
    input.ctrl_key = interop::option_flag(scope, args, 1, "ctrlKey")?;
    input.shift_key = interop::option_flag(scope, args, 1, "shiftKey")?;
    input.alt_key = interop::option_flag(scope, args, 1, "altKey")?;
    input.meta_key = interop::option_flag(scope, args, 1, "metaKey")?;
    Ok(())
}

// ---- EventTarget ----

fn add_event_listener<'s, 'i>(scope: &mut PinScope<'s, 'i>, args: Args<'s>, mut rv: Rv<'s>) {
    run(scope, &mut rv, |scope| {
        let target = interop::this_target(scope, &args)?;
        let kind = interop::string_arg(scope, &args, 0)?;
        let Some(callback) = interop::optional_listener_arg(scope, &args, 1)? else {
            return Ok(interop::undefined(scope));
        };
        let capture = interop::option_flag(scope, &args, 2, "capture")?;
        // The same listener, with the same capture flag, registers once.
        let wanted = local(scope, &callback).cast::<Value>();
        let repeats = world(scope)
            .listeners_with_ids(target, &kind)
            .into_iter()
            .filter(|(_, listener_capture, _)| *listener_capture == capture)
            .any(|(_, _, listener)| local(scope, &listener).strict_equals(wanted));
        if !repeats {
            let once = interop::option_flag(scope, &args, 2, "once")?;
            let passive = interop::option_flag(scope, &args, 2, "passive")?;
            world_mut(scope).add_listener(
                target,
                &kind,
                callback,
                Listen {
                    capture,
                    once,
                    passive,
                    ..Listen::default()
                },
            );
        }
        Ok(interop::undefined(scope))
    });
}

fn remove_event_listener<'s, 'i>(scope: &mut PinScope<'s, 'i>, args: Args<'s>, mut rv: Rv<'s>) {
    run(scope, &mut rv, |scope| {
        let target = interop::this_target(scope, &args)?;
        let kind = interop::string_arg(scope, &args, 0)?;
        let Some(callback) = interop::optional_listener_arg(scope, &args, 1)? else {
            return Ok(interop::undefined(scope));
        };
        let capture = interop::option_flag(scope, &args, 2, "capture")?;
        let wanted = local(scope, &callback).cast::<Value>();
        let ids: Vec<_> = world(scope)
            .listeners_with_ids(target, &kind)
            .into_iter()
            .filter(|(_, listener_capture, _)| *listener_capture == capture)
            .filter(|(_, _, listener)| local(scope, listener).strict_equals(wanted))
            .map(|(id, _, _)| id)
            .collect();
        world_mut(scope).remove_listeners(target, &kind, &ids);
        Ok(interop::undefined(scope))
    });
}

fn dispatch_event<'s, 'i>(scope: &mut PinScope<'s, 'i>, args: Args<'s>, mut rv: Rv<'s>) {
    run(scope, &mut rv, |scope| {
        let target = interop::this_target(scope, &args)?;
        let event = interop::event_arg(scope, &args, 0)?;
        let prevented = dispatch(scope, target, event)?;
        Ok(boolean(scope, !prevented))
    });
}

// ---- `on*` handlers ----

/// The event kind an `on*` property names.
fn handler_kind(scope: &PinScope<'_, '_>, name: Local<'_, v8::Name>) -> Option<&'static str> {
    let name = name.to_rust_string_lossy(scope);
    let kind = name.strip_prefix("on")?;
    HANDLED.iter().copied().find(|handled| *handled == kind)
}

fn holder_target(scope: &PinScope<'_, '_>, args: &PropArgs<'_>) -> Target {
    interop::node_of(scope, args.holder()).map_or(Target::Window, Target::Node)
}

fn on_getter<'s, 'i, 'a, 'r>(
    scope: &mut PinScope<'s, 'i>,
    name: Local<'a, v8::Name>,
    args: PropArgs<'a>,
    mut rv: ReturnValue<'r, v8::Value>,
) {
    let Some(kind) = handler_kind(scope, name) else {
        rv.set_null();
        return;
    };
    let target = holder_target(scope, &args);
    match world(scope).handler(target, kind) {
        Some(handler) => rv.set(local(scope, &handler).cast()),
        None => rv.set_null(),
    }
}

/// The window's `on*` properties are its own, so their setter has the
/// shape V8 hands an accessor; the work is the same as a node's.
fn window_on_setter<'s, 'i, 'a>(
    scope: &mut PinScope<'s, 'i>,
    name: Local<'a, v8::Name>,
    value: Local<'a, Value>,
    args: PropArgs<'a>,
    _rv: ReturnValue<()>,
) {
    on_setter(scope, name, value, args);
}

fn on_setter<'s, 'i, 'a>(
    scope: &mut PinScope<'s, 'i>,
    name: Local<'a, v8::Name>,
    value: Local<'a, Value>,
    args: PropArgs<'a>,
) {
    run_setter(scope, |scope| {
        let Some(kind) = handler_kind(scope, name) else {
            return Ok(());
        };
        let target = holder_target(scope, &args);
        let handler = interop::listener_value(scope, value)?;
        let mut world = world_mut(scope);
        let ids = world.handler_ids(target, kind);
        world.remove_listeners(target, kind, &ids);
        if let Some(handler) = handler {
            world.add_listener(
                target,
                kind,
                handler,
                Listen {
                    handler: true,
                    ..Listen::default()
                },
            );
        }
        Ok(())
    });
}

// ---- Reading an event ----

fn with_event<'s, 'a, R>(
    scope: &PinScope<'s, '_>,
    args: &PropArgs<'a>,
    read: impl FnOnce(&EventData) -> R,
) -> Result<R, Thrown> {
    let (_, key) =
        interop::tagged_of(scope, args.holder()).ok_or_else(|| interop::illegal(scope))?;
    (tagged_is_event(scope, key))
        .then(|| world(scope).event(key).map(read))
        .flatten()
        .ok_or_else(|| interop::illegal(scope))
}

fn tagged_is_event(scope: &PinScope<'_, '_>, key: NodeKey) -> bool {
    world(scope).event(key).is_some()
}

/// The event a method was called on.
fn event_of<'s>(scope: &PinScope<'s, '_>, args: &Args<'s>) -> Result<NodeKey, Thrown> {
    let (tag, key) = interop::this_tagged(scope, args)?;
    (tag == EVENT && tagged_is_event(scope, key))
        .then_some(key)
        .ok_or_else(|| interop::illegal(scope))
}

/// Change the event a method was called on.
fn change_event(
    scope: &PinScope<'_, '_>,
    args: &Args<'_>,
    change: impl FnOnce(&mut EventData),
) -> Result<(), Thrown> {
    let key = event_of(scope, args)?;
    world_mut(scope)
        .event_mut(key)
        .map(change)
        .ok_or_else(|| interop::illegal(scope))
}

/// An accessor over the whole event.
macro_rules! event_getter {
    ($name:ident, |$scope:ident, $event:ident| $read:expr) => {
        fn $name<'s, 'i, 'a, 'r>(
            $scope: &mut PinScope<'s, 'i>,
            _name: Local<'a, v8::Name>,
            args: PropArgs<'a>,
            mut rv: ReturnValue<'r, v8::Value>,
        ) {
            let $scope: &PinScope<'s, '_> = $scope;
            let read = |$event: &EventData| -> Local<'s, Value> { $read };
            if let Ok(value) = with_event($scope, &args, read) {
                rv.set(value);
            }
        }
    };
}

event_getter!(event_type, |scope, event| string(scope, &event.kind));
event_getter!(event_phase, |scope, event| number(
    scope,
    f64::from(event.phase)
));
event_getter!(event_bubbles, |scope, event| boolean(scope, event.bubbles));
event_getter!(event_cancelable, |scope, event| boolean(
    scope,
    event.cancelable
));
event_getter!(event_default_prevented, |scope, event| {
    boolean(scope, event.default_prevented)
});
event_getter!(event_time_stamp, |scope, event| number(
    scope,
    event.time_stamp
));
event_getter!(event_is_trusted, |scope, event| boolean(
    scope,
    event.trusted
));
event_getter!(event_composed, |scope, _event| boolean(scope, false));
event_getter!(cancel_bubble_get, |scope, event| boolean(
    scope,
    event.stopped
));
event_getter!(return_value_get, |scope, event| {
    boolean(scope, !event.default_prevented)
});
event_getter!(input_detail, |scope, event| number(
    scope,
    f64::from(event.input.detail)
));
event_getter!(input_view, |scope, _event| interop::window(scope).cast());
event_getter!(custom_detail, |scope, event| match &event.detail {
    Some(detail) => local(scope, detail).cast(),
    None => null(scope),
});

/// An accessor over a number of an event's input details.
macro_rules! input_getter {
    ($name:ident, $read:expr) => {
        fn $name<'s, 'i, 'a, 'r>(
            scope: &mut PinScope<'s, 'i>,
            _name: Local<'a, v8::Name>,
            args: PropArgs<'a>,
            mut rv: ReturnValue<'r, v8::Value>,
        ) {
            let scope: &PinScope<'s, '_> = scope;
            let read =
                |event: &EventData| -> Local<'s, Value> { number(scope, $read(&event.input)) };
            if let Ok(value) = with_event(scope, &args, read) {
                rv.set(value);
            }
        }
    };
}

/// An accessor over a flag of an event's input details.
macro_rules! input_flag {
    ($name:ident, $read:expr) => {
        fn $name<'s, 'i, 'a, 'r>(
            scope: &mut PinScope<'s, 'i>,
            _name: Local<'a, v8::Name>,
            args: PropArgs<'a>,
            mut rv: ReturnValue<'r, v8::Value>,
        ) {
            let scope: &PinScope<'s, '_> = scope;
            let read =
                |event: &EventData| -> Local<'s, Value> { boolean(scope, $read(&event.input)) };
            if let Ok(value) = with_event(scope, &args, read) {
                rv.set(value);
            }
        }
    };
}

/// An accessor over a text of an event's input details.
macro_rules! input_text {
    ($name:ident, $field:ident) => {
        fn $name<'s, 'i, 'a, 'r>(
            scope: &mut PinScope<'s, 'i>,
            _name: Local<'a, v8::Name>,
            args: PropArgs<'a>,
            mut rv: ReturnValue<'r, v8::Value>,
        ) {
            let scope: &PinScope<'s, '_> = scope;
            let read =
                |event: &EventData| -> Local<'s, Value> { string(scope, &event.input.$field) };
            if let Ok(value) = with_event(scope, &args, read) {
                rv.set(value);
            }
        }
    };
}

input_getter!(mouse_button, |input: &Input| f64::from(input.button));
input_getter!(mouse_buttons, |input: &Input| f64::from(input.buttons));
input_getter!(mouse_client_x, |input: &Input| input.client_x);
input_getter!(mouse_client_y, |input: &Input| input.client_y);
input_getter!(mouse_screen_x, |input: &Input| input.screen_x);
input_getter!(mouse_screen_y, |input: &Input| input.screen_y);
input_getter!(mouse_which, |input: &Input| f64::from(input.button + 1));
input_getter!(key_key_code, |input: &Input| f64::from(input.key_code));
input_flag!(key_repeat, |_: &Input| false);
input_getter!(key_location, |_: &Input| 0.0);
input_flag!(input_alt_key, |input: &Input| input.alt_key);
input_flag!(input_ctrl_key, |input: &Input| input.ctrl_key);
input_flag!(input_meta_key, |input: &Input| input.meta_key);
input_flag!(input_shift_key, |input: &Input| input.shift_key);
input_text!(key_key, key);
input_text!(key_code, code);

/// The event constants, on every event constructor and its prototype.
pub fn constants(scope: &PinScope<'_, '_>, templates: &Templates<'_>) {
    for interface in [
        Interface::Event,
        Interface::CustomEvent,
        Interface::UiEvent,
        Interface::MouseEvent,
        Interface::KeyboardEvent,
    ] {
        let Some(constructor) = templates.get(interface).get_function(scope) else {
            continue;
        };
        for (name, value) in [
            ("NONE", 0),
            ("CAPTURING_PHASE", 1),
            ("AT_TARGET", 2),
            ("BUBBLING_PHASE", 3),
        ] {
            crate::builder::constant(scope, constructor, name, value);
        }
    }
}

/// Make an event for the engine, outside any constructor.
pub fn create(
    scope: &PinScope<'_, '_>,
    interface: Interface,
    kind: String,
    bubbles: bool,
    cancelable: bool,
) -> NodeKey {
    let data = EventData::new(
        interface,
        kind,
        bubbles,
        cancelable,
        interop::world(scope).now(),
    );
    interop::world_mut(scope).new_event(data)
}

/// Compile `source` as the body of a function taking `parameters`. An
/// error goes to the console and comes back as `None`.
pub fn compile_function(
    scope: &mut PinScope<'_, '_>,
    source: &str,
    parameters: &str,
) -> Option<v8::Global<v8::Function>> {
    v8::tc_scope!(let tc, scope);
    let code = v8::String::new(tc, &format!("(function ({parameters}) {{\n{source}\n}})"))
        .expect("out of memory");
    let resource = v8::String::new(tc, "inline handler").expect("out of memory");
    let origin = v8::ScriptOrigin::new(
        tc,
        resource.cast(),
        0,
        0,
        false,
        0,
        None,
        false,
        false,
        false,
        None,
    );
    let run = v8::Script::compile(tc, code, Some(&origin)).and_then(|script| script.run(tc));
    let Some(value) = run else {
        let error = stint_js::caught!(tc);
        interop::world_mut(tc).log(Level::Uncaught, format!("Uncaught {}", error.describe()));
        return None;
    };
    let function = value
        .is_function()
        .then(|| value.to_object(tc))
        .flatten()
        .map(|object| object.cast::<v8::Function>())?;
    Some(v8::Global::new(tc, function))
}

fn mouse_related_target<'s, 'i, 'a, 'r>(
    _scope: &mut PinScope<'s, 'i>,
    _name: Local<'a, v8::Name>,
    _args: PropArgs<'a>,
    mut rv: ReturnValue<'r, v8::Value>,
) {
    rv.set_null();
}

/// `target` and `currentTarget`, as wrappers.
macro_rules! target_getter {
    ($name:ident, $field:ident) => {
        fn $name<'s, 'i, 'a, 'r>(
            scope: &mut PinScope<'s, 'i>,
            _name: Local<'a, v8::Name>,
            args: PropArgs<'a>,
            mut rv: ReturnValue<'r, v8::Value>,
        ) {
            let read = |event: &EventData| event.$field;
            match with_event(scope, &args, read) {
                Ok(Some(target)) => match wrap_target(scope, target) {
                    Some(wrapper) => rv.set(wrapper.cast()),
                    None => rv.set_null(),
                },
                // One a script's own target is handling. See `retarget`.
                _ => match args.holder().get_private(scope, own_target(scope)) {
                    Some(target) if target.is_object() => rv.set(target),
                    _ => rv.set_null(),
                },
            }
        }
    };
}

fn own_target<'s>(scope: &PinScope<'s, '_>) -> Local<'s, v8::Private> {
    let name = interop::string(scope, "stint:target").cast();
    v8::Private::for_api(scope, Some(name))
}

/// Say which object that is not a node or the window an event is at.
pub fn retarget<'s>(scope: &mut PinScope<'s, '_>, args: Args<'s>, mut rv: Rv<'s>) {
    run(scope, &mut rv, |scope| {
        interop::event_arg(scope, &args, 0)?;
        args.get(0)
            .cast::<v8::Object>()
            .set_private(scope, own_target(scope), args.get(1));
        Ok(interop::undefined(scope))
    });
}

target_getter!(event_target, target);
target_getter!(event_current_target, current_target);

fn cancel_bubble_set<'s, 'i, 'a>(
    scope: &mut PinScope<'s, 'i>,
    _name: Local<'a, v8::Name>,
    value: Local<'a, Value>,
    args: PropArgs<'a>,
) {
    let stop = value.boolean_value(scope);
    change_holder(scope, &args, |event| event.stopped = stop);
}

fn return_value_set<'s, 'i, 'a>(
    scope: &mut PinScope<'s, 'i>,
    _name: Local<'a, v8::Name>,
    value: Local<'a, Value>,
    args: PropArgs<'a>,
) {
    let keep = value.boolean_value(scope);
    if !keep {
        change_holder(scope, &args, |event| event.default_prevented = true);
    }
}

/// Change the event an accessor sits on.
fn change_holder(
    scope: &PinScope<'_, '_>,
    args: &PropArgs<'_>,
    change: impl FnOnce(&mut EventData),
) {
    let Some((_, key)) = interop::tagged_of(scope, args.holder()) else {
        return;
    };
    let _ = world_mut(scope).event_mut(key).map(change);
}

fn prevent_default<'s, 'i>(scope: &mut PinScope<'s, 'i>, args: Args<'s>, mut rv: Rv<'s>) {
    run(scope, &mut rv, |scope| {
        change_event(scope, &args, |event| {
            if event.cancelable {
                event.default_prevented = true;
            }
        })?;
        Ok(interop::undefined(scope))
    });
}

fn stop_propagation<'s, 'i>(scope: &mut PinScope<'s, 'i>, args: Args<'s>, mut rv: Rv<'s>) {
    run(scope, &mut rv, |scope| {
        change_event(scope, &args, |event| event.stopped = true)?;
        Ok(interop::undefined(scope))
    });
}

fn stop_immediate_propagation<'s, 'i>(
    scope: &mut PinScope<'s, 'i>,
    args: Args<'s>,
    mut rv: Rv<'s>,
) {
    run(scope, &mut rv, |scope| {
        change_event(scope, &args, |event| {
            event.stopped = true;
            event.stopped_immediately = true;
        })?;
        Ok(interop::undefined(scope))
    });
}

fn composed_path<'s, 'i>(scope: &mut PinScope<'s, 'i>, args: Args<'s>, mut rv: Rv<'s>) {
    run(scope, &mut rv, |scope| {
        event_of(scope, &args)?;
        Ok(v8::Array::new(scope, 0).cast())
    });
}

fn init_event<'s, 'i>(scope: &mut PinScope<'s, 'i>, args: Args<'s>, mut rv: Rv<'s>) {
    run(scope, &mut rv, |scope| {
        let key = event_of(scope, &args)?;
        let kind = interop::string_arg(scope, &args, 0)?;
        let bubbles = interop::boolean_arg(scope, &args, 1, false)?;
        let cancelable = interop::boolean_arg(scope, &args, 2, false)?;
        if let Some(event) = world_mut(scope).event_mut(key)
            && !event.in_dispatch
        {
            event.kind = kind;
            event.bubbles = bubbles;
            event.cancelable = cancelable;
        }
        Ok(interop::undefined(scope))
    });
}

// ---- Dispatch ----

/// One target's turn: which listeners, in which phase.
struct Step {
    target: Target,
    phase: u8,
    listeners: Vec<Listener>,
}

/// Make an event the engine itself fires, and dispatch it.
pub fn fire(
    scope: &mut PinScope<'_, '_>,
    target: Target,
    interface: Interface,
    kind: &str,
    bubbles: bool,
    cancelable: bool,
) -> Result<NodeKey, Thrown> {
    let mut data = EventData::new(
        interface,
        kind.to_owned(),
        bubbles,
        cancelable,
        world(scope).now(),
    );
    data.trusted = true;
    let event = world_mut(scope).new_event(data);
    dispatch(scope, target, event)?;
    Ok(event)
}

/// Dispatch `event` on `target`. `Ok(true)` when a listener cancelled it
/// with `preventDefault`, and `Err` when V8 stopped a listener.
pub fn dispatch(
    scope: &mut PinScope<'_, '_>,
    target: Target,
    event: NodeKey,
) -> Result<bool, Thrown> {
    let (kind, bubbles) = {
        let mut world = world_mut(scope);
        let data = world
            .event_mut(event)
            .ok_or_else(|| interop::illegal(scope))?;
        if data.in_dispatch {
            return Err(interop::throw(
                scope,
                "the event is already being dispatched",
            ));
        }
        data.in_dispatch = true;
        data.target = Some(target);
        data.current_target = None;
        data.phase = 0;
        data.stopped = false;
        data.stopped_immediately = false;
        (data.kind.clone(), data.bubbles)
    };

    let path = path(scope, target);
    use_attribute_handlers(scope, &path, &kind);

    // Capturing goes down from the window to just above the target, the
    // target's own listeners run in the order they were registered whatever
    // their capture flag, and bubbling goes back up when the event bubbles.
    let ancestors = &path[1..];
    let mut steps = Vec::with_capacity(path.len() * 2);
    for step_target in ancestors.iter().rev() {
        steps.push(Step {
            target: *step_target,
            phase: 1,
            listeners: world(scope).listeners(*step_target, &kind, true),
        });
    }
    let mut at_target = world(scope).listeners(target, &kind, true);
    at_target.extend(world(scope).listeners(target, &kind, false));
    steps.push(Step {
        target,
        phase: 2,
        listeners: at_target,
    });
    if bubbles {
        for step_target in ancestors {
            steps.push(Step {
                target: *step_target,
                phase: 3,
                listeners: world(scope).listeners(*step_target, &kind, false),
            });
        }
    }

    let mut stopped = false;
    'steps: for step in steps {
        if flags(scope, event).0 {
            break;
        }
        let (Some(this), Some(wrapper)) =
            (wrap_target(scope, step.target), wrap_event(scope, event))
        else {
            break;
        };
        for listener in step.listeners {
            if flags(scope, event).1 {
                break;
            }
            // A listener an earlier one removed on a target further along
            // the path no longer runs.
            if !world(scope).has_listener(step.target, &kind, listener.id) {
                continue;
            }
            if let Some(data) = world_mut(scope).event_mut(event) {
                data.current_target = Some(step.target);
                data.phase = step.phase;
            }
            let failed =
                interop::call_listener(scope, &listener.callback, this.cast(), &[wrapper.cast()]);
            if listener.how.handler
                && matches!(failed, Ok(true))
                && let Some(data) = world_mut(scope).event_mut(event)
                && data.cancelable
            {
                data.default_prevented = true;
            }
            let terminated = failed.as_ref().is_err_and(|error| error.terminated);
            // A stopped listener is not an uncaught error: whoever stopped
            // it says so.
            if let Err(error) = failed
                && !terminated
            {
                world_mut(scope).log(Level::Uncaught, format!("Uncaught {}", error.describe()));
            }
            if listener.how.once {
                world_mut(scope).remove_listeners(step.target, &kind, &[listener.id]);
            }
            if terminated {
                stopped = true;
                break 'steps;
            }
        }
    }

    let prevented = world_mut(scope)
        .event_mut(event)
        .map(|data| {
            data.in_dispatch = false;
            data.current_target = None;
            data.phase = 0;
            data.stopped = false;
            data.stopped_immediately = false;
            data.default_prevented
        })
        .unwrap_or(false);
    if stopped {
        return Err(Thrown);
    }
    Ok(prevented)
}

/// `(stopped, stopped immediately)`.
fn flags(scope: &PinScope<'_, '_>, event: NodeKey) -> (bool, bool) {
    world(scope)
        .event(event)
        .map(|data| (data.stopped, data.stopped_immediately))
        .unwrap_or_default()
}

/// From the target up to the window. Every event has the whole path; one
/// that does not bubble only skips the last phase.
fn path(scope: &PinScope<'_, '_>, target: Target) -> Vec<Target> {
    let mut path = vec![target];
    if let Target::Node(key) = target {
        let above: Vec<NodeKey> =
            world(scope).with_document(|document| document.ancestors(key).collect());
        path.extend(above.into_iter().map(Target::Node));
        path.push(Target::Window);
    }
    path
}

/// Compile and register `on*` attributes along the path, the first time an
/// event of this kind arrives.
fn use_attribute_handlers(scope: &mut PinScope<'_, '_>, path: &[Target], kind: &str) {
    for target in path.iter().copied() {
        let Target::Node(key) = target else {
            continue;
        };
        let attribute = format!("on{kind}");
        let source = {
            let world = world(scope);
            if world.handler_ids(target, kind).is_empty() {
                world.with_document(|document| {
                    document.attribute(key, &attribute).map(str::to_owned)
                })
            } else {
                None
            }
        };
        let Some(source) = source else {
            continue;
        };
        if let Some(function) = compile_handler(scope, &source)
            && world(scope).with_document(|document| document.contains(key))
        {
            world_mut(scope).add_listener(
                target,
                kind,
                function,
                Listen {
                    handler: true,
                    ..Listen::default()
                },
            );
        }
    }
}

/// An inline handler's body, wrapped as a function of `event`.
fn compile_handler(scope: &mut PinScope<'_, '_>, source: &str) -> Option<v8::Global<v8::Function>> {
    compile_function(scope, source, "event")
}
