//! `DOMRect`: a rectangle, and what a script makes of it.

use crate::glue::{Cx, Js, Platform, Thrown};
use crate::platform::{Object as Kept, Rect};
use crate::world::Interface;

pub fn construct(
    cx: &mut Cx<'_, '_, '_>,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Result<stint_dom::NodeKey, Thrown> {
    Ok(cx.world_mut().platform_objects.insert(Kept::Rect(Rect {
        x,
        y,
        width,
        height,
    })))
}

pub fn get_x(_cx: &mut Cx<'_, '_, '_>, this: stint_dom::NodeKey) -> Result<f64, Thrown> {
    rect(_cx, this).map(|rect| rect.x)
}

pub fn set_x(cx: &mut Cx<'_, '_, '_>, this: stint_dom::NodeKey, value: f64) -> Result<(), Thrown> {
    if let Some(rect) = cx.world_mut().platform_objects.rect_mut(this) {
        rect.x = value;
    }
    Ok(())
}

pub fn get_y(_cx: &mut Cx<'_, '_, '_>, this: stint_dom::NodeKey) -> Result<f64, Thrown> {
    rect(_cx, this).map(|rect| rect.y)
}

pub fn set_y(cx: &mut Cx<'_, '_, '_>, this: stint_dom::NodeKey, value: f64) -> Result<(), Thrown> {
    if let Some(rect) = cx.world_mut().platform_objects.rect_mut(this) {
        rect.y = value;
    }
    Ok(())
}

pub fn get_width(_cx: &mut Cx<'_, '_, '_>, this: stint_dom::NodeKey) -> Result<f64, Thrown> {
    rect(_cx, this).map(|rect| rect.width)
}

pub fn set_width(
    cx: &mut Cx<'_, '_, '_>,
    this: stint_dom::NodeKey,
    value: f64,
) -> Result<(), Thrown> {
    if let Some(rect) = cx.world_mut().platform_objects.rect_mut(this) {
        rect.width = value;
    }
    Ok(())
}

pub fn get_height(_cx: &mut Cx<'_, '_, '_>, this: stint_dom::NodeKey) -> Result<f64, Thrown> {
    rect(_cx, this).map(|rect| rect.height)
}

pub fn set_height(
    cx: &mut Cx<'_, '_, '_>,
    this: stint_dom::NodeKey,
    value: f64,
) -> Result<(), Thrown> {
    if let Some(rect) = cx.world_mut().platform_objects.rect_mut(this) {
        rect.height = value;
    }
    Ok(())
}

pub fn get_top(cx: &mut Cx<'_, '_, '_>, this: stint_dom::NodeKey) -> Result<f64, Thrown> {
    let rect = rect(cx, this)?;
    Ok(rect.y + rect.height.min(0.0))
}

pub fn get_right(cx: &mut Cx<'_, '_, '_>, this: stint_dom::NodeKey) -> Result<f64, Thrown> {
    let rect = rect(cx, this)?;
    Ok(rect.x + rect.width.max(0.0))
}

pub fn get_bottom(cx: &mut Cx<'_, '_, '_>, this: stint_dom::NodeKey) -> Result<f64, Thrown> {
    let rect = rect(cx, this)?;
    Ok(rect.y + rect.height.max(0.0))
}

pub fn get_left(cx: &mut Cx<'_, '_, '_>, this: stint_dom::NodeKey) -> Result<f64, Thrown> {
    let rect = rect(cx, this)?;
    Ok(rect.x + rect.width.min(0.0))
}

pub fn to_json<'s>(cx: &mut Cx<'_, 's, '_>, this: stint_dom::NodeKey) -> Result<Js<'s>, Thrown> {
    let rect = rect(cx, this)?;
    let top = rect.y + rect.height.min(0.0);
    let right = rect.x + rect.width.max(0.0);
    let bottom = rect.y + rect.height.max(0.0);
    let left = rect.x + rect.width.min(0.0);
    let object = crate::glue::object(cx);
    for (name, value) in [
        ("x", rect.x),
        ("y", rect.y),
        ("width", rect.width),
        ("height", rect.height),
        ("top", top),
        ("right", right),
        ("bottom", bottom),
        ("left", left),
    ] {
        let key = crate::interop::name(cx.scope_mut(), name);
        let value = crate::interop::number(cx.scope_mut(), value);
        let _ = object.set(cx.scope_mut(), key.cast(), value);
    }
    Ok(Js(object.cast()))
}

/// The rectangle at `this`.
fn rect(cx: &Cx<'_, '_, '_>, this: stint_dom::NodeKey) -> Result<Rect, Thrown> {
    cx.world()
        .platform_objects
        .rect(this)
        .copied()
        .ok_or_else(|| cx.throw("Illegal invocation"))
}

/// The rectangle as an object scripts can hold.
pub fn platform(cx: &mut Cx<'_, '_, '_>, rect: Rect) -> Platform {
    Platform {
        interface: Interface::DomRect,
        key: cx.world_mut().platform_objects.insert(Kept::Rect(rect)),
    }
}
