//! `StyleSheetList`: no style sheets until there is a CSSOM.

use stint_dom::NodeKey;

use crate::glue::{Cx, Platform, Thrown};
use crate::world::Interface;

/// The document's style sheet list, which is the same object each time.
pub fn style_sheets(cx: &mut Cx<'_, '_, '_>) -> Result<Platform, Thrown> {
    Ok(Platform {
        interface: Interface::StyleSheetList,
        key: cx.world_mut().platform_objects.style_sheets(),
    })
}

pub fn get_length(_cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<u32, Thrown> {
    Ok(0)
}

pub fn item(
    _cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
    _index: u32,
) -> Result<Option<Platform>, Thrown> {
    Ok(None)
}
