//! `HTMLCollection`: a live list of elements.

use stint_dom::NodeKey;

use crate::glue::{Cx, Thrown};

/// The HTML Standard's namespace.
const HTML: &str = "http://www.w3.org/1999/xhtml";

pub fn get_length(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<u32, Thrown> {
    crate::native::node_list::get_length(cx, this)
}

pub fn item(cx: &mut Cx<'_, '_, '_>, this: NodeKey, index: u32) -> Result<Option<NodeKey>, Thrown> {
    crate::native::node_list::item(cx, this, index)
}

/// The first element whose `id`, or whose `name` in the HTML namespace,
/// is `name`.
pub fn named_item(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    name: String,
) -> Result<Option<NodeKey>, Thrown> {
    let Some(what) = cx.world().platform_objects.listing(this) else {
        return Ok(None);
    };
    Ok(cx.read(|_, document| {
        what.items(document).into_iter().find(|element| {
            let named = document
                .namespace(*element)
                .is_some_and(|namespace| &**namespace == HTML)
                && document
                    .attribute(*element, "name")
                    .is_some_and(|it| it == name);
            named
                || document
                    .attribute(*element, "id")
                    .is_some_and(|id| id == name)
        })
    }))
}
