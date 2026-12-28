//! `ProcessingInstruction`.

use stint_dom::NodeKey;

use crate::glue::{Cx, Thrown};

/// `target`.
pub fn get_target(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    Ok(cx.read(|_, document| {
        document
            .instruction(this)
            .map_or("", |instruction| &*instruction.target)
            .to_owned()
    }))
}
