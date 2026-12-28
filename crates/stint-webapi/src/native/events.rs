//! What the `on*` attributes of a target read and write, and how an
//! event is made. Dispatch is in `events.rs`.

use stint_dom::NodeKey;

use crate::glue::{Cx, EventKey, Js, Thrown};
use crate::interop;
use crate::world::{Interface, Listen, Target};

/// The `on*` handler of `kind` on the node, or `null`.
pub fn handler<'s>(cx: &mut Cx<'_, 's, '_>, this: NodeKey, kind: &str) -> Result<Js<'s>, Thrown> {
    let kept = cx.world().handler(Target::Node(this), kind);
    let scope = cx.scope_mut();
    let value = match kept {
        Some(kept) => interop::local(scope, &kept).cast(),
        None => interop::null(scope),
    };
    Ok(Js(value))
}

/// Set it: what is not callable clears it, as a browser's `null` does.
pub fn set_handler<'s>(
    cx: &mut Cx<'_, 's, '_>,
    this: NodeKey,
    kind: &str,
    value: Js<'s>,
) -> Result<(), Thrown> {
    let handler = interop::listener_value(cx.scope_mut(), value.0)?;
    let target = Target::Node(this);
    let mut world = cx.world_mut();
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
}

/// A new event of `interface`, with no type, that neither bubbles nor
/// can be cancelled: what `document.createEvent` makes.
pub fn create(cx: &mut Cx<'_, '_, '_>, interface: Interface) -> Result<EventKey, Thrown> {
    let key = crate::events::create(cx.scope_mut(), interface, String::new(), false, false);
    Ok(EventKey(key))
}
