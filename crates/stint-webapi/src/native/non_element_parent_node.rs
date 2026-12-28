//! `NonElementParentNode`: finding an element below a document or a
//! fragment.

use stint_dom::NodeKey;

use crate::glue::{Cx, Thrown};

pub fn get_element_by_id(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    element_id: String,
) -> Result<Option<NodeKey>, Thrown> {
    Ok(cx.read(|_, document| {
        let wanted = element_id.trim();
        if wanted.is_empty() {
            return None;
        }
        document
            .subtree(this)
            .find(|node| document.is_element(*node) && document.id(*node) == Some(wanted))
    }))
}
