//! `Text`.

use stint_dom::NodeKey;

use crate::glue::{Cx, Thrown};
use crate::native::{length, offset_of, text_of, too_far};

/// `new Text(data)`.
pub fn construct(cx: &mut Cx<'_, '_, '_>, data: String) -> Result<NodeKey, Thrown> {
    Ok(cx.change(|document| document.create_text_node(&data)))
}

/// `splitText`: a new text node with what follows the `offset`th
/// character, in this node's place after it.
pub fn split_text(cx: &mut Cx<'_, '_, '_>, this: NodeKey, offset: u32) -> Result<NodeKey, Thrown> {
    let outcome = cx.change(|document| {
        let text = document.data(this).unwrap_or_default().to_owned();
        let length = length(document, this);
        if offset > length {
            return Err(length);
        }
        let at = offset_of(&text, offset);
        let node = document.create_text_node(&text[at..]);
        document.set_data(this, &text[..at]);
        if let Some(parent) = document.parent(this) {
            let after = document.next_sibling(this);
            document.insert_before(parent, node, after);
        }
        Ok(node)
    });
    outcome.map_err(|length| too_far(cx, "splitText", "Text", offset, length))
}

/// `wholeText`: the data of this node and of the text nodes beside it.
pub fn get_whole_text(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    Ok(cx.read(|_, document| {
        let mut first = this;
        while let Some(previous) = document.prev_sibling(first)
            && document.is_text(previous)
        {
            first = previous;
        }
        let mut text = String::new();
        let mut node = Some(first);
        while let Some(current) = node
            && document.is_text(current)
        {
            text.push_str(text_of(document, current));
            node = document.next_sibling(current);
        }
        text
    }))
}
