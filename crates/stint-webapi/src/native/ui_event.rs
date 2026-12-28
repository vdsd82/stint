//! `UIEvent`: an event with a detail count and a window it is for. What a
//! keyboard or pointer event adds is in its own module.

use stint_dom::NodeKey;

use crate::glue::{Cx, Js, Thrown};
use crate::interop;
use crate::native::event::{self, Init};
use crate::world::Interface;

/// `new UIEvent(type, uiEventInitDict)`.
pub fn construct<'s>(
    cx: &mut Cx<'_, 's, '_>,
    kind: String,
    given: Js<'s>,
) -> Result<NodeKey, Thrown> {
    let init = Init::read(cx, "UIEvent", "UIEventInit", given)?;
    Ok(event::build(cx, Interface::UiEvent, kind, &init))
}

pub fn get_detail(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<i32, Thrown> {
    event::read(cx, this, |event| event.input.detail)
}

/// The window, when there is one the event is for.
pub fn get_view<'s>(cx: &mut Cx<'_, 's, '_>, this: NodeKey) -> Result<Js<'s>, Thrown> {
    let view = event::read(cx, this, |event| event.input.view)?;
    let scope = cx.scope_mut();
    let value = if view {
        interop::window(scope).cast()
    } else {
        interop::null(scope)
    };
    Ok(Js(value))
}

/// Legacy: the key, as `keyCode` has it.
pub fn get_which(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<u32, Thrown> {
    event::read(cx, this, |event| event.input.key_code)
}
