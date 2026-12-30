//! `NonDocumentTypeChildNode`: the elements next to a node, whoever it is.

use stint_dom::NodeKey;

use crate::glue::{Cx, Thrown};

pub fn get_previous_element_sibling(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
) -> Result<Option<NodeKey>, Thrown> {
    Ok(cx.read(|_, document| {
        // Text and comments between the two are passed over.
        std::iter::successors(document.prev_sibling(this), |at| document.prev_sibling(*at))
            .find(|sibling| document.is_element(*sibling))
    }))
}

pub fn get_next_element_sibling(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
) -> Result<Option<NodeKey>, Thrown> {
    Ok(cx.read(|_, document| {
        // Text and comments between the two are passed over.
        std::iter::successors(document.next_sibling(this), |at| document.next_sibling(*at))
            .find(|sibling| document.is_element(*sibling))
    }))
}
