//! `InnerHTML`: an element's content as markup, read and written.

use stint_dom::{Document, NodeKey, import_subtree};

use crate::glue::{Cx, Thrown};

pub fn get_inner_html(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    Ok(cx.read(|_, document| stint_dom::to_inner_html(document, this)))
}

pub fn set_inner_html(cx: &mut Cx<'_, '_, '_>, this: NodeKey, html: String) -> Result<(), Thrown> {
    // Scripts inserted as markup remain inert.
    let parsed = fragment(cx, this, &html);
    let children = fragment_children(&parsed);
    let mut scripts = Vec::new();
    cx.change(|document| {
        // A template's markup is its contents, not its children.
        let this = document.ensure_template_contents(this).unwrap_or(this);
        document.clear_children(this);
        for child in &children {
            if let Some(copy) = import_subtree(document, &parsed, *child) {
                document.append_child(this, copy);
                scripts.push(copy);
            }
        }
    });
    silence(cx, &scripts);
    Ok(())
}

/// Take the scripts of the markup to have run: they never do.
pub(crate) fn silence(cx: &mut Cx<'_, '_, '_>, roots: &[NodeKey]) {
    for root in roots {
        cx.world_mut().silence_scripts(*root);
    }
}

pub(crate) fn fragment(cx: &mut Cx<'_, '_, '_>, parent: NodeKey, html: &str) -> Document {
    let name = cx
        .read(|_, doc| doc.element(parent).map(|e| e.name.clone()))
        .unwrap_or_else(|| stint_dom::html_name("body"));
    stint_dom::builder::fragment(name, html)
}

pub(crate) fn fragment_children(parsed: &Document) -> Vec<NodeKey> {
    parsed
        .document_element()
        .map(|root| parsed.children(root).collect())
        .unwrap_or_default()
}
