//! `Event`: what every event is, whichever interface it shows. The
//! constructors of the other event interfaces make theirs with [`build`],
//! from what [`Init`] reads.

use stint_dom::NodeKey;
use v8::{Local, Value};

use crate::glue::{Cx, Js, Thrown};
use crate::interop;
use crate::world::{EventData, Input, Interface, Target};

/// `new Event(type, eventInitDict)`.
pub fn construct<'s>(
    cx: &mut Cx<'_, 's, '_>,
    kind: String,
    init: Js<'s>,
) -> Result<NodeKey, Thrown> {
    let init = Init::read(cx, "Event", "EventInit", init)?;
    Ok(build(cx, Interface::Event, kind, &init))
}

/// Make an event of `interface` as `init` says.
pub(crate) fn build(
    cx: &mut Cx<'_, '_, '_>,
    interface: Interface,
    kind: String,
    init: &Init,
) -> NodeKey {
    let mut data = EventData::new(
        interface,
        kind,
        init.bubbles,
        init.cancelable,
        cx.world().now(),
    );
    data.composed = init.composed;
    data.input = init.input.clone();
    cx.world_mut().new_event(data)
}

/// What the `…Init` dictionaries say an event is: `EventInit`, and what
/// the dictionaries for UI events add to it.
#[derive(Default)]
pub(crate) struct Init {
    pub bubbles: bool,
    pub cancelable: bool,
    pub composed: bool,
    pub input: Input,
}

impl Init {
    /// Read what a script gave. `dictionary` names the type for the error
    /// when the value is not a dictionary at all; nothing given is the
    /// defaults.
    pub(crate) fn read(
        cx: &mut Cx<'_, '_, '_>,
        interface: &str,
        dictionary: &str,
        given: Js<'_>,
    ) -> Result<Init, Thrown> {
        let mut out = Init::default();
        if given.0.is_null_or_undefined() {
            return Ok(out);
        }
        let Some(init) = interop::object_of(cx.scope_mut(), given.0) else {
            return Err(cx.throw(format!(
                "Failed to construct '{interface}': The provided value is not of type '{dictionary}'."
            )));
        };
        out.bubbles = flag(cx, init, "bubbles")?;
        out.cancelable = flag(cx, init, "cancelable")?;
        out.composed = flag(cx, init, "composed")?;
        out.input = input(cx, init)?;
        Ok(out)
    }
}

/// The member `name` of `init`, when it is there and not `undefined`.
pub(crate) fn member<'s>(
    cx: &mut Cx<'_, 's, '_>,
    init: Local<'_, v8::Object>,
    name: &str,
) -> Result<Option<Local<'s, Value>>, Thrown> {
    let scope = cx.scope_mut();
    Ok(init
        .get(scope, interop::name(scope, name).cast())
        .filter(|value| !value.is_undefined()))
}

/// The member `name` as a dictionary has a boolean: missing is false.
pub(crate) fn flag(
    cx: &mut Cx<'_, '_, '_>,
    init: Local<'_, v8::Object>,
    name: &str,
) -> Result<bool, Thrown> {
    Ok(member(cx, init, name)?.is_some_and(|value| value.boolean_value(cx.scope_mut())))
}

/// The member `name` through `convert`, or `fallback` when it is not there.
fn with_member<T>(
    cx: &mut Cx<'_, '_, '_>,
    init: Local<'_, v8::Object>,
    name: &str,
    fallback: T,
    convert: impl FnOnce(&mut Cx<'_, '_, '_>, Local<'_, Value>) -> Result<T, Thrown>,
) -> Result<T, Thrown> {
    match member(cx, init, name)? {
        Some(value) => convert(cx, value),
        None => Ok(fallback),
    }
}

/// What `UIEventInit`, `MouseEventInit` and `KeyboardEventInit` add, each
/// as it is when not told otherwise.
pub(crate) fn input(cx: &mut Cx<'_, '_, '_>, init: Local<'_, v8::Object>) -> Result<Input, Thrown> {
    use crate::glue::{dom_string, long, short, unsigned_long, unsigned_short};
    Ok(Input {
        detail: with_member(cx, init, "detail", 0, long)?,
        // A window the event is for, when a script gave one.
        view: member(cx, init, "view")?.is_some_and(|view| !view.is_null_or_undefined()),
        key: with_member(cx, init, "key", String::new(), dom_string)?,
        code: with_member(cx, init, "code", String::new(), dom_string)?,
        key_code: with_member(cx, init, "keyCode", 0, unsigned_long)?,
        location: with_member(cx, init, "location", 0, unsigned_long)?,
        repeat: flag(cx, init, "repeat")?,
        ctrl_key: flag(cx, init, "ctrlKey")?,
        shift_key: flag(cx, init, "shiftKey")?,
        alt_key: flag(cx, init, "altKey")?,
        meta_key: flag(cx, init, "metaKey")?,
        screen_x: f64::from(with_member(cx, init, "screenX", 0, long)?),
        screen_y: f64::from(with_member(cx, init, "screenY", 0, long)?),
        client_x: f64::from(with_member(cx, init, "clientX", 0, long)?),
        client_y: f64::from(with_member(cx, init, "clientY", 0, long)?),
        button: i32::from(with_member(cx, init, "button", 0, short)?),
        buttons: u32::from(with_member(cx, init, "buttons", 0, unsigned_short)?),
    })
}

// ---- Reading an event ----

/// Read the event a member was called on.
pub(crate) fn read<R>(
    cx: &Cx<'_, '_, '_>,
    this: NodeKey,
    read: impl FnOnce(&EventData) -> R,
) -> Result<R, Thrown> {
    let world = cx.world();
    let Some(event) = world.event(this) else {
        return Err(interop::illegal(cx.scope()));
    };
    Ok(read(event))
}

/// Change the event a member was called on.
fn change(
    cx: &Cx<'_, '_, '_>,
    this: NodeKey,
    change: impl FnOnce(&mut EventData),
) -> Result<(), Thrown> {
    let mut world = cx.world_mut();
    let Some(event) = world.event_mut(this) else {
        return Err(interop::illegal(cx.scope()));
    };
    change(event);
    Ok(())
}

pub fn get_type(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    read(cx, this, |event| event.kind.clone())
}

pub fn get_bubbles(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<bool, Thrown> {
    read(cx, this, |event| event.bubbles)
}

pub fn get_cancelable(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<bool, Thrown> {
    read(cx, this, |event| event.cancelable)
}

pub fn get_composed(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<bool, Thrown> {
    read(cx, this, |event| event.composed)
}

pub fn get_is_trusted(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<bool, Thrown> {
    read(cx, this, |event| event.trusted)
}

pub fn get_default_prevented(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<bool, Thrown> {
    read(cx, this, |event| event.default_prevented)
}

/// The canceled flag read the other way round, as `returnValue` has it.
pub fn get_return_value(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<bool, Thrown> {
    read(cx, this, |event| !event.default_prevented)
}

/// Setting `returnValue` to `false` cancels the event; nothing else does.
pub fn set_return_value(cx: &mut Cx<'_, '_, '_>, this: NodeKey, value: bool) -> Result<(), Thrown> {
    if value {
        return Ok(());
    }
    change(cx, this, EventData::cancel)
}

pub fn get_cancel_bubble(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<bool, Thrown> {
    read(cx, this, |event| event.stopped)
}

/// Setting `cancelBubble` to `true` stops the event; nothing else does.
pub fn set_cancel_bubble(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    value: bool,
) -> Result<(), Thrown> {
    if value {
        change(cx, this, |event| event.stopped = true)
    } else {
        Ok(())
    }
}

pub fn get_event_phase(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<u16, Thrown> {
    read(cx, this, |event| u16::from(event.phase))
}

/// Milliseconds since the realm was made, as `performance.now()` counts.
pub fn get_time_stamp(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<f64, Thrown> {
    read(cx, this, |event| event.time_stamp)
}

pub fn get_target<'s>(cx: &mut Cx<'_, 's, '_>, this: NodeKey) -> Result<Js<'s>, Thrown> {
    target(cx, this, |event| event.target)
}

/// The target, as Internet Explorer named it.
pub fn get_src_element<'s>(cx: &mut Cx<'_, 's, '_>, this: NodeKey) -> Result<Js<'s>, Thrown> {
    target(cx, this, |event| event.target)
}

pub fn get_current_target<'s>(cx: &mut Cx<'_, 's, '_>, this: NodeKey) -> Result<Js<'s>, Thrown> {
    target(cx, this, |event| event.current_target)
}

/// A target as JavaScript sees it: the wrapper of the node, the window,
/// or, for a target a script made, what the script said it was. See
/// `events::retarget`.
fn target<'s>(
    cx: &mut Cx<'_, 's, '_>,
    this: NodeKey,
    which: impl FnOnce(&EventData) -> Option<Target>,
) -> Result<Js<'s>, Thrown> {
    let which = read(cx, this, which)?;
    let scope = cx.scope_mut();
    let value = match which {
        Some(target) => interop::wrap_target(scope, target).map(|wrapper| wrapper.cast::<Value>()),
        None => interop::wrap_event(scope, this)
            .and_then(|wrapper| wrapper.get_private(scope, crate::events::own_target(scope)))
            .map(|kept| kept.cast::<Value>())
            .filter(|value| value.is_object()),
    };
    Ok(Js(value.unwrap_or_else(|| interop::null(scope))))
}

/// The path from the target up to the window. Outside a dispatch there is
/// none, as the DOM Standard says; inside one, no tree is closed, so the
/// whole path is seen.
pub fn composed_path<'s>(cx: &mut Cx<'_, 's, '_>, this: NodeKey) -> Result<Js<'s>, Thrown> {
    let path = read(cx, this, |event| event.path.clone())?;
    let scope = cx.scope_mut();
    let values = path
        .iter()
        .filter_map(|target| interop::wrap_target(scope, *target))
        .map(|wrapper| wrapper.cast::<Value>())
        .collect::<Vec<_>>();
    Ok(Js(interop::array(scope, values).cast()))
}

// ---- Changing an event ----

pub fn stop_propagation(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<(), Thrown> {
    change(cx, this, |event| event.stopped = true)
}

pub fn stop_immediate_propagation(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<(), Thrown> {
    change(cx, this, |event| {
        event.stopped = true;
        event.stopped_immediately = true;
    })
}

/// Cancel the event, unless it cannot be cancelled: not `cancelable`, or
/// from inside a passive listener.
pub fn prevent_default(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<(), Thrown> {
    change(cx, this, EventData::cancel)
}

/// Give an event from `document.createEvent` its type, as legacy scripts
/// do. While the event is being dispatched it changes nothing.
pub fn init_event(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    kind: String,
    bubbles: bool,
    cancelable: bool,
) -> Result<(), Thrown> {
    change(cx, this, |event| {
        if event.in_dispatch {
            return;
        }
        event.kind = kind;
        event.bubbles = bubbles;
        event.cancelable = cancelable;
        event.initialized = true;
        event.trusted = false;
        event.target = None;
        event.stopped = false;
        event.stopped_immediately = false;
        event.default_prevented = false;
    })
}
