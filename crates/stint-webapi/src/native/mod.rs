//! What the generated bindings call: one module per interface, with a
//! typed function per member. A function takes the scope it runs in and
//! the node the member is for, reads or changes the document, and answers
//! with its result; [`Thrown`] means JavaScript already has the error.

pub mod attr;
pub mod character_data;
pub mod child_node;
pub mod comment;
pub(crate) mod computed;
pub mod css_style_declaration;
pub mod custom_event;
pub mod dedicated_worker_global_scope;
pub(crate) mod dimensions;
pub mod document;
pub mod document_fragment;
pub mod document_type;
pub mod dom_rect;
pub mod dom_rect_list;
pub mod dom_token_list;
pub mod element;
pub mod event;
pub mod event_target;
pub mod events;
pub mod html_collection;
pub mod html_element;
pub mod inner_html;
pub mod keyboard_event;
pub mod mouse_event;
pub mod named_node_map;
pub mod node;
pub mod node_list;
pub mod non_document_type_child_node;
pub mod non_element_parent_node;
pub mod parent_node;
pub mod processing_instruction;
pub mod style;
pub mod style_sheet_list;
pub mod text;
pub mod ui_event;
pub mod url;
pub mod worker_global_scope;
pub mod worker_location;
pub mod worker_navigator;

use std::ops::Range;

use stint_dom::Document;

use crate::glue::{Cx, Thrown};

/// The text of a text, comment or processing-instruction node.
pub(crate) fn text_of(document: &Document, this: stint_dom::NodeKey) -> &str {
    document.data(this).unwrap_or_default()
}

/// How long it is, in the units the DOM counts: UTF-16 code units, so a
/// character outside the Basic Multilingual Plane is two.
pub(crate) fn length(document: &Document, this: stint_dom::NodeKey) -> u32 {
    document
        .data(this)
        .map_or(0, |data| data.encode_utf16().count() as u32)
}

/// Where in `text` UTF-16 unit `at` starts, in bytes. The text is kept as
/// UTF-8, which cannot hold half of a surrogate pair, so a unit that
/// falls inside one stands for where the pair ends.
pub(crate) fn offset_of(text: &str, at: u32) -> usize {
    let mut units = 0u32;
    for (index, letter) in text.char_indices() {
        if at <= units {
            return index;
        }
        units += letter.len_utf16() as u32;
    }
    text.len()
}

/// The bytes of the `count` units from the `at`th.
pub(crate) fn range(text: &str, at: u32, count: u32) -> Range<usize> {
    let start = offset_of(text, at);
    let end = offset_of(text, at.saturating_add(count));
    start..end
}

/// The exception for an offset past the end of a node's data, as a
/// browser words it.
pub(crate) fn too_far(
    cx: &mut Cx<'_, '_, '_>,
    operation: &str,
    interface: &str,
    offset: u32,
    length: u32,
) -> Thrown {
    cx.error(
        "IndexSizeError",
        format!(
            "Failed to execute '{operation}' on '{interface}': The offset {offset} is greater than the node's length ({length})."
        ),
    )
}
