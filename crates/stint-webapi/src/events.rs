//! The window's `on*` properties, and dispatch.
//!
//! The event interfaces and `EventTarget` are generated from the IDL. The
//! window is still bound by hand, and its `on*` properties are its own; a
//! node's are bound from the Web IDL.
//!
//! Dispatch comes in two halves. First the plan: the path from the window
//! down to the target, and copies of the listeners at each step. Then the
//! run, during which the world is only ever borrowed between two calls
//! into JavaScript, because a listener may change anything.

use stint_dom::NodeKey;
use v8::{Global, Local, PinScope, ReturnValue, Value};

use crate::builder::{Templates, accessor};
use crate::interop::{self, Args, PropArgs, Rv, Thrown, run, run_setter, world, world_mut};
use crate::world::{EventData, Interface, Level, Listen, Listener, Target};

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

/// The window's `on*` properties, as HTML's `GlobalEventHandlers` gives it
/// them: on the window's own instance.
pub fn install(scope: &PinScope<'_, '_, ()>, templates: &Templates<'_>) {
    let window = templates.instance(scope, Interface::Window);
    for kind in HANDLED {
        let name = format!("on{kind}");
        accessor(scope, window, &name, on_getter, on_setter);
    }
}

// ---- The window's `on*` handlers ----

/// The event kind an `on*` property names.
fn handler_kind(scope: &PinScope<'_, '_>, name: Local<'_, v8::Name>) -> Option<&'static str> {
    let name = name.to_rust_string_lossy(scope);
    let kind = name.strip_prefix("on")?;
    HANDLED.iter().copied().find(|handled| *handled == kind)
}

/// The target an `on*` property was read or written on: the window, unless
/// the holder wraps a node, which a script can arrange with the accessor
/// it borrowed.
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
    match world(scope).handler(holder_target(scope, &args), kind) {
        Some(handler) => rv.set(interop::local(scope, &handler).cast()),
        None => rv.set_null(),
    }
}

fn on_setter<'s, 'i, 'a>(
    scope: &mut PinScope<'s, 'i>,
    name: Local<'a, v8::Name>,
    value: Local<'a, Value>,
    args: PropArgs<'a>,
    _rv: ReturnValue<()>,
) {
    run_setter(scope, |scope| {
        let Some(kind) = handler_kind(scope, name) else {
            return Ok(());
        };
        let property = format!("on{kind}");
        let handler = interop::handler(scope, value, &property, "Window")?;
        // The function is what says this handler is the one registered.
        let original = handler
            .as_ref()
            .map(|handler| interop::widen(scope, handler));
        let target = holder_target(scope, &args);
        let mut world = world_mut(scope);
        let ids = world.handler_ids(target, kind);
        world.remove_listeners(target, kind, &ids);
        // `null` clears the handler; a function is the handler.
        if let (Some(handler), Some(original)) = (handler, original) {
            world.add_listener(
                target,
                kind,
                handler,
                original,
                Listen {
                    handler: true,
                    ..Listen::default()
                },
            );
        }
        Ok(())
    });
}

// ---- Making an event ----

/// Make an event for the engine, outside any constructor: what
/// `document.createEvent` gives, with no type until `initEvent` says one.
pub fn create(scope: &PinScope<'_, '_>, interface: Interface) -> NodeKey {
    let mut data = EventData::new(
        interface,
        String::new(),
        false,
        false,
        interop::world(scope).now(),
    );
    data.initialized = false;
    interop::world_mut(scope).new_event(data)
}

/// Make an event the engine itself fires, and dispatch it. The event comes
/// back for whoever asks whether it was cancelled.
pub fn fire(
    scope: &mut PinScope<'_, '_>,
    target: Target,
    interface: Interface,
    kind: &str,
    bubbles: bool,
    cancelable: bool,
) -> Result<NodeKey, Thrown> {
    let event = make(scope, interface, kind, bubbles, cancelable, true);
    dispatch(scope, target, event)?;
    Ok(event)
}

/// Make an event a node's method fires in a script's stead, as `click()`
/// does, and dispatch it. The DOM Standard has it that a browser makes
/// this one for the script, so it is not trusted.
pub fn synthesize(
    scope: &mut PinScope<'_, '_>,
    target: NodeKey,
    interface: Interface,
    kind: &str,
    bubbles: bool,
    cancelable: bool,
) -> Result<(), Thrown> {
    let event = make(scope, interface, kind, bubbles, cancelable, false);
    dispatch(scope, Target::Node(target), event).map(|_| ())
}

fn make(
    scope: &PinScope<'_, '_>,
    interface: Interface,
    kind: &str,
    bubbles: bool,
    cancelable: bool,
    trusted: bool,
) -> NodeKey {
    let mut data = EventData::new(
        interface,
        kind.to_owned(),
        bubbles,
        cancelable,
        interop::world(scope).now(),
    );
    data.trusted = trusted;
    // A UI event the engine makes comes from the window, and would cross
    // into a shadow tree.
    if matches!(
        interface,
        Interface::UiEvent | Interface::MouseEvent | Interface::KeyboardEvent
    ) {
        data.input.view = true;
        data.composed = true;
    }
    interop::world_mut(scope).new_event(data)
}

/// Compile `source` as the body of a function taking `parameters`. An
/// error goes to the console and comes back as `None`.
pub fn compile_function(
    scope: &mut PinScope<'_, '_>,
    source: &str,
    parameters: &str,
) -> Option<Global<v8::Function>> {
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
    Some(Global::new(tc, function))
}

/// The private property that says which object a script's own target an
/// event is at. See [`retarget`].
pub(crate) fn own_target<'s>(scope: &PinScope<'s, '_>) -> Local<'s, v8::Private> {
    let name = interop::string(scope, "stint:target").cast();
    v8::Private::for_api(scope, Some(name))
}

/// Say which object, that is neither a node nor the window, an event is
/// at: a target a script made, which the shims dispatch on.
pub fn retarget<'s>(scope: &mut PinScope<'s, '_>, args: Args<'s>, mut rv: Rv<'s>) {
    run(scope, &mut rv, |scope| {
        interop::event_arg(scope, &args, 0)?;
        args.get(0)
            .cast::<v8::Object>()
            .set_private(scope, own_target(scope), args.get(1));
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

/// Dispatch `event` on `target`. `Ok(true)` when a listener cancelled it
/// with `preventDefault`, and `Err` when V8 stopped a listener.
pub fn dispatch(
    scope: &mut PinScope<'_, '_>,
    target: Target,
    event: NodeKey,
) -> Result<bool, Thrown> {
    let path = path(scope, target);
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
        data.path = path.clone();
        data.phase = 0;
        data.stopped = false;
        data.stopped_immediately = false;
        data.in_passive_listener = false;
        (data.kind.clone(), data.bubbles)
    };

    use_attribute_handlers(scope, &path, &kind);

    // Capturing goes down from the window to just above the target, the
    // target's own listeners run, and bubbling goes back up when the event
    // bubbles.
    let ancestors = &path[1..];
    let mut steps = Vec::with_capacity(path.len() * 2);
    for step_target in ancestors.iter().rev() {
        steps.push(Step {
            target: *step_target,
            phase: 1,
            listeners: world(scope).listeners(*step_target, &kind, true),
        });
    }
    // At the target, the order they were registered in decides, whatever
    // their capture flag.
    steps.push(Step {
        target,
        phase: 2,
        listeners: world(scope).listeners_in_order(target, &kind),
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
        let (Some(this), Some(wrapper)) = (
            interop::wrap_target(scope, step.target),
            interop::wrap_event(scope, event),
        ) else {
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
                data.in_passive_listener = listener.how.passive;
            }
            let failed =
                interop::call_listener(scope, &listener.callback, this.cast(), &[wrapper.cast()]);
            // A handler that returns `false` cancels the event, as setting
            // `returnValue` to `false` would.
            if listener.how.handler && matches!(failed, Ok(true)) {
                world_mut(scope).event_mut(event).map(EventData::cancel);
            }
            let terminated = failed.as_ref().is_err_and(|error| error.terminated);
            // A stopped listener is not an uncaught error: whoever stopped
            // it says so.
            if let Err(error) = failed
                && !terminated
            {
                world_mut(scope).log(Level::Uncaught, format!("Uncaught {}", error.describe()));
            }
            if let Some(data) = world_mut(scope).event_mut(event) {
                data.in_passive_listener = false;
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
            data.path.clear();
            data.phase = 0;
            data.stopped = false;
            data.stopped_immediately = false;
            data.in_passive_listener = false;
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
            let original = interop::widen(scope, &function);
            world_mut(scope).add_listener(
                target,
                kind,
                function,
                original,
                Listen {
                    handler: true,
                    ..Listen::default()
                },
            );
        }
    }
}

/// An inline handler's body, wrapped as a function of `event`.
fn compile_handler(scope: &mut PinScope<'_, '_>, source: &str) -> Option<Global<v8::Function>> {
    compile_function(scope, source, "event")
}
