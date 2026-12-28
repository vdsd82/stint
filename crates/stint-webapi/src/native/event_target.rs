//! `EventTarget`: where events land. A node and the window both answer its
//! members, and the receiver says which of them is asked.

use v8::{Function, Local, PinScope, Value};

use crate::glue::{Cx, EventKey, Js, Thrown};
use crate::interop::{self, Args, Rv};
use crate::native::event::{flag, member};
use crate::world::{Listen, Target};

pub fn add_event_listener<'s>(
    cx: &mut Cx<'_, 's, '_>,
    this: Target,
    kind: String,
    callback: Option<Js<'s>>,
    options: Js<'s>,
) -> Result<(), Thrown> {
    // `null` adds nothing, as the DOM Standard says.
    let Some(callback) = callback else {
        return Ok(());
    };
    let Some(callback) = interop::listener(
        cx.scope_mut(),
        callback.0,
        "addEventListener",
        "EventTarget",
        2,
    )?
    else {
        return Ok(());
    };
    let listen = read_options(cx, &options)?;
    if let Some(signal) = &listen.signal
        && aborted(cx, *signal)?
    {
        return Ok(());
    }
    // The same listener, with the same capture flag, registers once.
    let repeats = cx
        .world()
        .listeners_with_ids(this, &kind)
        .into_iter()
        .any(|(_, capture, original)| capture == listen.capture && original == callback.original);
    if !repeats {
        let id = cx.world_mut().add_listener(
            this,
            &kind,
            callback.callback,
            callback.original,
            Listen {
                capture: listen.capture,
                once: listen.once,
                passive: listen.passive,
                ..Listen::default()
            },
        );
        if let Some(signal) = listen.signal {
            release_on_abort(cx, this, &kind, id, signal)?;
        }
    }
    Ok(())
}

pub fn remove_event_listener<'s>(
    cx: &mut Cx<'_, 's, '_>,
    this: Target,
    kind: String,
    callback: Option<Js<'s>>,
    options: Js<'s>,
) -> Result<(), Thrown> {
    let Some(callback) = callback else {
        return Ok(());
    };
    let Some(callback) = interop::listener(
        cx.scope_mut(),
        callback.0,
        "removeEventListener",
        "EventTarget",
        2,
    )?
    else {
        return Ok(());
    };
    let Options { capture, .. } = read_options(cx, &options)?;
    let ids: Vec<u64> = cx
        .world()
        .listeners_with_ids(this, &kind)
        .into_iter()
        .filter(|(_, registered, original)| {
            *registered == capture && *original == callback.original
        })
        .map(|(id, _, _)| id)
        .collect();
    cx.world_mut().remove_listeners(this, &kind, &ids);
    Ok(())
}

/// Dispatch the event on the target, and say what a script sees: `false`
/// when a listener cancelled it.
pub fn dispatch_event<'s>(
    cx: &mut Cx<'_, 's, '_>,
    this: Target,
    event: EventKey,
) -> Result<bool, Thrown> {
    let name = interface_of(cx, this);
    let (pending, uninitialized) = {
        let world = cx.world();
        let Some(data) = world.event(event.0) else {
            return Err(interop::illegal(cx.scope()));
        };
        (data.in_dispatch, !data.initialized)
    };
    if pending || uninitialized {
        return Err(cx.error(
            "InvalidStateError",
            format!(
                "Failed to execute 'dispatchEvent' on '{name}': The event is already being dispatched."
            ),
        ));
    }
    // A script's dispatch is never trusted.
    if let Some(data) = cx.world_mut().event_mut(event.0) {
        data.trusted = false;
    }
    // What a script sees is whether the event went ahead: `false` only
    // when a listener cancelled it.
    crate::events::dispatch(cx.scope_mut(), this, event.0).map(|cancelled| !cancelled)
}

/// The interface the receiver shows, for a message that names it.
fn interface_of(cx: &Cx<'_, '_, '_>, this: Target) -> &'static str {
    match this {
        Target::Window => "Window",
        Target::Node(key) => cx.world().wrapper_interface(interop::NODE, key).name(),
    }
}

/// What an `AddEventListenerOptions` or an `EventListenerOptions` says, or
/// the boolean that stands in for `capture`.
#[derive(Default)]
struct Options<'s> {
    capture: bool,
    once: bool,
    passive: bool,
    signal: Option<Local<'s, v8::Object>>,
}

fn read_options<'s>(cx: &mut Cx<'_, 's, '_>, value: &Js<'s>) -> Result<Options<'s>, Thrown> {
    let mut out = Options::default();
    if value.0.is_boolean() {
        out.capture = value.0.boolean_value(cx.scope_mut());
        return Ok(out);
    }
    let Some(object) = interop::object_of(cx.scope_mut(), value.0) else {
        return Ok(out);
    };
    out.capture = flag(cx, object, "capture")?;
    out.once = flag(cx, object, "once")?;
    out.passive = flag(cx, object, "passive")?;
    out.signal = member(cx, object, "signal")?
        .filter(|signal| !signal.is_null())
        .and_then(|signal| signal.to_object(cx.scope_mut()));
    Ok(out)
}

fn aborted(cx: &mut Cx<'_, '_, '_>, signal: Local<'_, v8::Object>) -> Result<bool, Thrown> {
    let scope = cx.scope_mut();
    Ok(signal
        .get(scope, interop::name(scope, "aborted").cast())
        .is_some_and(|aborted| aborted.boolean_value(scope)))
}

/// Have the listener go when `signal` aborts, as `signal` in the options
/// says: the signal is told to call, once, what removes the listener.
fn release_on_abort<'s>(
    cx: &mut Cx<'_, 's, '_>,
    target: Target,
    kind: &str,
    id: u64,
    signal: Local<'s, v8::Object>,
) -> Result<(), Thrown> {
    cx.world_mut().arm_signal(id, target, kind);
    let scope = cx.scope_mut();
    let id = v8::Integer::new_from_unsigned(scope, id as u32).cast::<Value>();
    let Some(release) = v8::Function::builder(released).data(id).build(scope) else {
        return Ok(());
    };
    let Some(add) = signal
        .get(scope, interop::name(scope, "addEventListener").cast())
        .filter(|add| add.is_function())
    else {
        return Ok(());
    };
    let once = interop::object(scope);
    let _ = once.set(
        scope,
        interop::name(scope, "once").cast(),
        interop::boolean(scope, true),
    );
    let arguments = [interop::string(scope, "abort"), release.cast(), once.cast()];
    let _ = add
        .cast::<Function>()
        .call(scope, signal.cast(), &arguments);
    Ok(())
}

/// Remove the listener an aborted signal was to release. The callback's
/// data is the listener's id.
fn released<'s>(scope: &mut PinScope<'s, '_>, args: Args<'s>, _rv: Rv<'s>) {
    let id = u64::from(args.data().uint32_value(scope).unwrap_or_default());
    interop::world_mut(scope).released(id);
}
