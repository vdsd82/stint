//! `NamedNodeMap`: the `attributes` of an element, one `Attr` for each.

use stint_dom::NodeKey;

use crate::glue::{Cx, Platform, Thrown};
use crate::native::attr;

pub fn get_length(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<u32, Thrown> {
    let Some(element) = element(cx, this) else {
        return Ok(0);
    };
    let count = cx.read(|_, document| document.attributes(element).len());
    Ok(u32::try_from(count).unwrap_or(u32::MAX))
}

pub fn item(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    index: u32,
) -> Result<Option<Platform>, Thrown> {
    let Some(element) = element(cx, this) else {
        return Ok(None);
    };
    Ok(attr::object_at(cx, element, index as usize))
}

pub fn get_named_item(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    qualified_name: String,
) -> Result<Option<Platform>, Thrown> {
    let Some(element) = element(cx, this) else {
        return Ok(None);
    };
    Ok(attr::object_named(cx, element, &qualified_name))
}

pub fn get_named_item_ns(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    namespace: Option<String>,
    local_name: String,
) -> Result<Option<Platform>, Thrown> {
    let Some(element) = element(cx, this) else {
        return Ok(None);
    };
    Ok(attr::object_in(
        cx,
        element,
        namespace.as_deref().unwrap_or_default(),
        &local_name,
    ))
}

pub fn set_named_item(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    attr: Platform,
) -> Result<Option<Platform>, Thrown> {
    let Some(element) = element(cx, this) else {
        return Ok(None);
    };
    attr::set_on(cx, element, attr.key)
}

pub fn set_named_item_ns(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    attr: Platform,
) -> Result<Option<Platform>, Thrown> {
    set_named_item(cx, this, attr)
}

pub fn remove_named_item(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    qualified_name: String,
) -> Result<Platform, Thrown> {
    let Some(element) = element(cx, this) else {
        return Err(missing(cx, "removeNamedItem", &qualified_name));
    };
    attr::remove_named(cx, element, &qualified_name)
        .ok_or_else(|| missing(cx, "removeNamedItem", &qualified_name))
}

pub fn remove_named_item_ns(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    namespace: Option<String>,
    local_name: String,
) -> Result<Platform, Thrown> {
    let Some(element) = element(cx, this) else {
        return Err(missing(cx, "removeNamedItemNS", &local_name));
    };
    attr::remove_in(
        cx,
        element,
        namespace.as_deref().unwrap_or_default(),
        &local_name,
    )
    .ok_or_else(|| missing(cx, "removeNamedItemNS", &local_name))
}

/// The element whose attributes the map lists.
fn element(cx: &Cx<'_, '_, '_>, this: NodeKey) -> Option<NodeKey> {
    cx.world()
        .platform_objects
        .get(this)
        .and_then(|object| object.element())
}

/// The exception for an attribute the element does not have.
fn missing(cx: &mut Cx<'_, '_, '_>, operation: &str, name: &str) -> Thrown {
    cx.error(
        "NotFoundError",
        format!(
            "Failed to execute '{operation}' on 'NamedNodeMap': No item with name '{name}' was found."
        ),
    )
}
