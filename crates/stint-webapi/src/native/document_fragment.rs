//! `DocumentFragment`: a node that holds children and finds elements
//! below it, through the mixins the DOM Standard has it include.

use stint_dom::NodeKey;

use crate::glue::{Cx, Thrown};

/// `new DocumentFragment()`.
pub fn construct(cx: &mut Cx<'_, '_, '_>) -> Result<NodeKey, Thrown> {
    Ok(cx.change(|document| document.create_document_fragment()))
}

pub use super::non_element_parent_node::get_element_by_id;
pub use super::parent_node::{
    append, get_child_element_count, get_children, get_first_element_child, get_last_element_child,
    prepend, query_selector, query_selector_all, replace_children,
};
