//! `NodeList`: what a live list of nodes answers. What it lists is the
//! platform object itself; the items come from the document each time.

use stint_dom::NodeKey;

use crate::glue::{Cx, Platform, Thrown};
use crate::world::{Collection, Interface};

pub fn item(cx: &mut Cx<'_, '_, '_>, this: NodeKey, index: u32) -> Result<Option<NodeKey>, Thrown> {
    let Some(what) = listing(cx, this) else {
        return Ok(None);
    };
    Ok(cx.world().collection_at(&what, index as usize))
}

pub fn get_length(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<u32, Thrown> {
    let Some(what) = listing(cx, this) else {
        return Ok(0);
    };
    let count = cx.world().collection_len(&what);
    Ok(u32::try_from(count).unwrap_or(u32::MAX))
}

/// What the collection at `this` lists.
fn listing(cx: &Cx<'_, '_, '_>, this: NodeKey) -> Option<Collection> {
    cx.world().platform_objects.listing(this)
}

/// A live collection of `interface` listing `what`: a new object, as
/// the DOM's methods answer.
pub fn fresh(
    cx: &mut Cx<'_, '_, '_>,
    interface: Interface,
    what: Collection,
) -> Result<Platform, Thrown> {
    let object = match interface {
        Interface::HtmlCollection => crate::platform::Object::HtmlCollection(what),
        _ => crate::platform::Object::NodeList(what),
    };
    Ok(Platform {
        interface,
        key: cx.world_mut().platform_objects.insert(object),
    })
}

/// The same, for an attribute marked `[SameObject]`: the same object
/// each time.
pub fn same(
    cx: &mut Cx<'_, '_, '_>,
    interface: Interface,
    what: Collection,
) -> Result<Platform, Thrown> {
    let object = match interface {
        Interface::HtmlCollection => crate::platform::Object::HtmlCollection(what),
        _ => crate::platform::Object::NodeList(what),
    };
    Ok(Platform {
        interface,
        key: cx.world_mut().platform_objects.collection(object),
    })
}
