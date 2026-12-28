//! `MouseEvent`: where the pointer is and which of its buttons went.
//! There is no layout here, so the page, the offset and the client all
//! place the pointer the same way.

use stint_dom::NodeKey;
use v8::{Global, Value};

use crate::glue::{Cx, Js, Thrown};
use crate::interop;
use crate::native::event::{self, Init};
use crate::world::Interface;

/// `new MouseEvent(type, eventInitDict)`.
pub fn construct<'s>(
    cx: &mut Cx<'_, 's, '_>,
    kind: String,
    given: Js<'s>,
) -> Result<NodeKey, Thrown> {
    let init = Init::read(cx, "MouseEvent", "MouseEventInit", given)?;
    let key = event::build(cx, Interface::MouseEvent, kind, &init);
    let related = interop::object_of(cx.scope_mut(), given.0)
        .and_then(|init| {
            let scope = cx.scope_mut();
            init.get(scope, interop::name(scope, "relatedTarget").cast())
        })
        .filter(|related| !related.is_null_or_undefined())
        .map(|related| Global::new(cx.scope_mut(), related));
    if let Some(data) = cx.world_mut().event_mut(key) {
        data.related = related;
    }
    Ok(key)
}

macro_rules! coordinates {
    ($($name:ident: $field:ident as $type:ty),* $(,)?) => {
        $(
            pub fn $name(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<$type, Thrown> {
                event::read(cx, this, |event| event.input.$field as $type)
            }
        )*
    };
}

coordinates! {
    get_x: client_x as f64,
    get_y: client_y as f64,
    get_offset_x: client_x as f64,
    get_offset_y: client_y as f64,
    get_client_x: client_x as i32,
    get_client_y: client_y as i32,
    get_page_x: client_x as i32,
    get_page_y: client_y as i32,
    get_screen_x: screen_x as i32,
    get_screen_y: screen_y as i32,
}

pub fn get_ctrl_key(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<bool, Thrown> {
    event::read(cx, this, |event| event.input.ctrl_key)
}

pub fn get_shift_key(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<bool, Thrown> {
    event::read(cx, this, |event| event.input.shift_key)
}

pub fn get_alt_key(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<bool, Thrown> {
    event::read(cx, this, |event| event.input.alt_key)
}

pub fn get_meta_key(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<bool, Thrown> {
    event::read(cx, this, |event| event.input.meta_key)
}

pub fn get_button(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<i16, Thrown> {
    event::read(cx, this, |event| event.input.button as i16)
}

pub fn get_buttons(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<u16, Thrown> {
    event::read(cx, this, |event| event.input.buttons as u16)
}

/// What a script said the related target is; a browser would have a node
/// or the window.
pub fn get_related_target<'s>(cx: &mut Cx<'_, 's, '_>, this: NodeKey) -> Result<Js<'s>, Thrown> {
    let related = event::read(cx, this, |event| event.related.clone())?;
    let scope = cx.scope_mut();
    let value = related.map_or_else(
        || interop::null(scope),
        |related| interop::local(scope, &related).cast::<Value>(),
    );
    Ok(Js(value))
}

/// Legacy: the button counted from one, so that no button is `0`.
pub fn get_which(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<u32, Thrown> {
    event::read(cx, this, |event| (event.input.button + 1).max(0) as u32)
}
