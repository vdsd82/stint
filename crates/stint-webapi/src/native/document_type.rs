//! `DocumentType`: what the DOM Standard gives a doctype, `Node` and
//! `ChildNode` apart.

use stint_dom::NodeKey;

use crate::glue::{Cx, Thrown};

pub use super::child_node::{after, before, remove, replace_with};

pub fn get_name(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    Ok(cx.read(|_, document| {
        document
            .doctype(this)
            .map_or_else(String::new, |doctype| doctype.name.to_string())
    }))
}

pub fn get_public_id(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    Ok(cx.read(|_, document| {
        document
            .doctype(this)
            .map_or_else(String::new, |doctype| doctype.public_id.to_string())
    }))
}

pub fn get_system_id(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    Ok(cx.read(|_, document| {
        document
            .doctype(this)
            .map_or_else(String::new, |doctype| doctype.system_id.to_string())
    }))
}
