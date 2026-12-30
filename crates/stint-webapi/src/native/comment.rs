//! `Comment`.

use stint_dom::NodeKey;

use crate::glue::{Cx, Thrown};

/// `new Comment(data)`.
pub fn construct(cx: &mut Cx<'_, '_, '_>, data: String) -> Result<NodeKey, Thrown> {
    Ok(cx.change(|document| document.create_comment(&data)))
}
