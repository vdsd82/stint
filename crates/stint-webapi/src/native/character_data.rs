//! `CharacterData`: the text that text nodes, comments and processing
//! instructions share, with what `ChildNode` and `NonDocumentTypeChildNode`
//! give them.

use stint_dom::NodeKey;

pub use super::child_node::{after, before, remove, replace_with};
pub use super::non_document_type_child_node::{
    get_next_element_sibling, get_previous_element_sibling,
};
use crate::glue::{Cx, Thrown};
use crate::native::{length, range, text_of, too_far};

/// `data`.
pub fn get_data(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    Ok(cx.read(|_, document| text_of(document, this).to_owned()))
}

/// `data`, written.
pub fn set_data(cx: &mut Cx<'_, '_, '_>, this: NodeKey, data: String) -> Result<(), Thrown> {
    cx.change(|document| document.set_data(this, &data));
    Ok(())
}

/// `length`: how many characters the data has.
pub fn get_length(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<u32, Thrown> {
    Ok(cx.read(|_, document| length(document, this)))
}

/// `appendData`.
pub fn append_data(cx: &mut Cx<'_, '_, '_>, this: NodeKey, data: String) -> Result<(), Thrown> {
    cx.change(|document| {
        let mut text = String::with_capacity(text_of(document, this).len() + data.len());
        text.push_str(text_of(document, this));
        text.push_str(&data);
        document.set_data(this, &text);
    });
    Ok(())
}

/// `insertData`.
pub fn insert_data(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    offset: u32,
    data: String,
) -> Result<(), Thrown> {
    replace(cx, this, "insertData", offset, 0, &data)
}

/// `deleteData`.
pub fn delete_data(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    offset: u32,
    count: u32,
) -> Result<(), Thrown> {
    replace(cx, this, "deleteData", offset, count, "")
}

/// `replaceData`.
pub fn replace_data(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    offset: u32,
    count: u32,
    data: String,
) -> Result<(), Thrown> {
    replace(cx, this, "replaceData", offset, count, &data)
}

/// `substringData`.
pub fn substring_data(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    offset: u32,
    count: u32,
) -> Result<String, Thrown> {
    let found = cx.read(|_, document| {
        let length = length(document, this);
        if offset > length {
            return Err(length);
        }
        let count = count.min(length - offset);
        Ok(text_of(document, this)[range(text_of(document, this), offset, count)].to_owned())
    });
    found.map_err(|length| too_far(cx, "substringData", "CharacterData", offset, length))
}

/// The DOM's "replace data" algorithm: `count` characters from `offset`
/// give way to `data`. An `offset` past the end is refused.
fn replace(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    operation: &str,
    offset: u32,
    count: u32,
    data: &str,
) -> Result<(), Thrown> {
    let outcome = cx.change(|document| {
        let text = text_of(document, this);
        let length = length(document, this);
        if offset > length {
            return Err(length);
        }
        let count = count.min(length - offset);
        let gone = range(text, offset, count);
        let mut out = String::with_capacity(text.len() - (gone.end - gone.start) + data.len());
        out.push_str(&text[..gone.start]);
        out.push_str(data);
        out.push_str(&text[gone.end..]);
        document.set_data(this, &out);
        Ok(())
    });
    outcome.map_err(|length| too_far(cx, operation, "CharacterData", offset, length))
}
