//! `KeyboardEvent`: which key went, and what else was held down.

use stint_dom::NodeKey;

use crate::glue::{Cx, Js, Thrown};
use crate::native::event::{self, Init};
use crate::world::Interface;

/// `new KeyboardEvent(type, eventInitDict)`.
pub fn construct<'s>(
    cx: &mut Cx<'_, 's, '_>,
    kind: String,
    given: Js<'s>,
) -> Result<NodeKey, Thrown> {
    let init = Init::read(cx, "KeyboardEvent", "KeyboardEventInit", given)?;
    Ok(event::build(cx, Interface::KeyboardEvent, kind, &init))
}

pub fn get_key(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    event::read(cx, this, |event| event.input.key.clone())
}

pub fn get_code(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    event::read(cx, this, |event| event.input.code.clone())
}

pub fn get_location(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<u32, Thrown> {
    event::read(cx, this, |event| event.input.location)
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

pub fn get_repeat(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<bool, Thrown> {
    event::read(cx, this, |event| event.input.repeat)
}

/// Composition is not modelled here, so no key event is in one.
pub fn get_is_composing(cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<bool, Thrown> {
    let _ = cx;
    Ok(false)
}

/// Legacy.
pub fn get_key_code(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<u32, Thrown> {
    event::read(cx, this, |event| event.input.key_code)
}

/// Legacy: the key code again.
pub fn get_which(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<u32, Thrown> {
    event::read(cx, this, |event| event.input.key_code)
}
