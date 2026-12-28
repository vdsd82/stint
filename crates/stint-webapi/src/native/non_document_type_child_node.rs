//! `NonDocumentTypeChildNode`: the elements next to a node, whoever it is.

use stint_dom::NodeKey;

use crate::glue::{Cx, Thrown};

pub fn get_previous_element_sibling(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
) -> Result<Option<NodeKey>, Thrown> {
    Ok(cx.read(|_, document| {
        document
            .prev_sibling(this)
            .filter(|sibling| document.is_element(*sibling))
    }))
}

pub fn get_next_element_sibling(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
) -> Result<Option<NodeKey>, Thrown> {
    Ok(cx.read(|_, document| {
        document
            .next_sibling(this)
            .filter(|sibling| document.is_element(*sibling))
    }))
}
