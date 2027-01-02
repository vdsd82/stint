//! What the `on*` attributes of a target read and write, and how an
//! event is made. Dispatch is in `events.rs`.

use v8::Global;

use stint_dom::NodeKey;

use crate::glue::{Cx, EventKey, Js, Thrown};
use crate::interop;
use crate::world::{Interface, Listen, Target};

/// The `on*` handler of `kind` on the node, or `null`.
pub fn handler<'s>(cx: &mut Cx<'_, 's, '_>, this: NodeKey, kind: &str) -> Result<Js<'s>, Thrown> {
    handler_at(cx, Target::Node(this), kind)
}

/// The `on*` handler of `kind` on any target, a worker's global included,
/// or `null`.
pub fn handler_at<'s>(
    cx: &mut Cx<'_, 's, '_>,
    target: Target,
    kind: &str,
) -> Result<Js<'s>, Thrown> {
    let target = crate::events::handled_at(cx.scope_mut(), target, kind);
    crate::events::use_attribute_handlers(cx.scope_mut(), &[target], kind);
    let kept = cx.world().handler(target, kind);
    let scope = cx.scope_mut();
    let value = match kept {
        Some(kept) => interop::local(scope, &kept).cast(),
        None => interop::null(scope),
    };
    Ok(Js(value))
}

/// Set it: what is not a function, and not `null`, is refused, as a
/// browser refuses it.
pub fn set_handler<'s>(
    cx: &mut Cx<'_, 's, '_>,
    this: NodeKey,
    kind: &str,
    value: Js<'s>,
) -> Result<(), Thrown> {
    set_handler_at(cx, Target::Node(this), kind, value, "HTMLElement")
}

/// Set it on any target, naming `interface` in the refusal.
pub fn set_handler_at<'s>(
    cx: &mut Cx<'_, 's, '_>,
    target: Target,
    kind: &str,
    value: Js<'s>,
    interface: &str,
) -> Result<(), Thrown> {
    let property = format!("on{kind}");
    let handler = interop::handler(cx.scope_mut(), value.0, &property, interface)?;
    let target = crate::events::handled_at(cx.scope_mut(), target, kind);
    crate::events::use_attribute_handlers(cx.scope_mut(), &[target], kind);
    let mut world = cx.world_mut();
    let ids = world.handler_ids(target, kind);
    world.remove_listeners(target, kind, &ids);
    if let Some(handler) = handler {
        let scope = cx.scope();
        let original = Global::new(scope, interop::local(scope, &handler).cast());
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
}

/// A new event of `interface`, with no type, that neither bubbles nor
/// can be cancelled: what `document.createEvent` makes, which a script
/// gives a type with `initEvent` before dispatching it.
pub fn create(cx: &mut Cx<'_, '_, '_>, interface: Interface) -> Result<EventKey, Thrown> {
    Ok(EventKey(crate::events::create(cx.scope_mut(), interface)))
}
