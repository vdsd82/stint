//! The frames of a page: how many it may show and how deep, and where
//! what they show goes in the document the page hands back.

use rustc_hash::FxHashMap as HashMap;

use stint_dom::{Document, NodeKey, Styles, import_subtree_as};

use crate::page::Shown;

/// How many frames one page may show, the top-level one aside. Each is a
/// realm with a document of its own, all on the one isolate.
pub const MAX_FRAMES: usize = 24;

/// How deep frames may nest: a frame the top-level document shows is one
/// deep.
pub const MAX_DEPTH: u8 = 4;

/// A copy of a document, as it is while the page is live: what a reader
/// of the page is given, where the page's own document stays where it is.
/// With which node of the copy is which node of the original.
pub(crate) fn copy_of(document: &Document) -> (Document, HashMap<NodeKey, NodeKey>) {
    let mut copy = Document::new();
    let mut keys = HashMap::default();
    for child in document
        .children(document.document_node())
        .collect::<Vec<_>>()
    {
        if let Some(imported) = import_subtree_as(&mut copy, document, child, &mut keys) {
            copy.append_child(copy.document_node(), imported);
        }
    }
    (copy, keys)
}

/// Put what each frame shows inside the `iframe` that shows it, so that a
/// reader of the page's document reads the frames where they are. A
/// frame's own frames go into the frame first, so the deepest come first.
/// An `iframe` that has left its document shows nothing. Each document's
/// styles are its own: they and those of what shows it do not mix.
pub(crate) fn inline(document: &mut Document, styles: &mut Styles, shown: &mut [Shown]) {
    for at in (0..shown.len()).rev() {
        let Some((parent, element)) = shown[at].shown_by else {
            continue;
        };
        let (frames, over) = shown.split_at_mut(at);
        let (into, into_styles): (&mut Document, &mut Styles) = if parent == 0 {
            (document, styles)
        } else {
            let over = &mut frames[parent - 1];
            (&mut over.document, &mut over.styles)
        };
        let from = &over[0].document;
        if !into.contains(element) {
            continue;
        }
        // What the frame shows is what is in its body.
        let root = from
            .elements_by_tag_name(from.document_node(), "body")
            .into_iter()
            .next()
            .unwrap_or_else(|| {
                from.document_element()
                    .unwrap_or_else(|| from.document_node())
            });
        let mut keys = HashMap::default();
        for child in from.children(root).collect::<Vec<_>>() {
            if let Some(copy) = import_subtree_as(into, from, child, &mut keys) {
                into.append_child(element, copy);
            }
        }
        into_styles.adopt(&over[0].styles, &keys);
        // The frame's `html` and `body` are not copied, but may hide it.
        let (displayed, visible) = over[0].styles.state(from, root);
        if !displayed || !visible {
            into_styles.hide(element, !displayed);
        }
    }
}
