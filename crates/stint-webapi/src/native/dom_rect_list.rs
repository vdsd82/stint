//! `DOMRectList`: the rectangles a layout would give an element. There is
//! none, so the list is empty.

use stint_dom::NodeKey;

use crate::glue::{Cx, Platform, Thrown};
use crate::world::Interface;

pub fn get_length(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<u32, Thrown> {
    let count = cx
        .world()
        .platform_objects
        .rects(this)
        .map_or(0, <[NodeKey]>::len);
    Ok(u32::try_from(count).unwrap_or(u32::MAX))
}

pub fn item(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    index: u32,
) -> Result<Option<Platform>, Thrown> {
    let found = cx
        .world()
        .platform_objects
        .rects(this)
        .and_then(|rects| rects.get(index as usize).copied());
    Ok(found.map(|key| Platform {
        interface: Interface::DomRect,
        key,
    }))
}

/// A new list of these rectangles, each made an object.
pub fn fresh(cx: &mut Cx<'_, '_, '_>, rects: Vec<crate::platform::Rect>) -> Platform {
    Platform {
        interface: Interface::DomRectList,
        key: cx.world_mut().platform_objects.rect_list(rects),
    }
}
