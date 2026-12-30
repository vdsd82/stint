//! Copying subtrees, within a document or between two.
//!
//! Nodes belong to one document's arena, so a node cannot simply be moved
//! into another document. It is rebuilt there instead, children and all.

use rustc_hash::FxHashMap as HashMap;

use crate::arena::NodeKey;
use crate::document::{Document, Step};
use crate::node::NodeKind;

/// Rebuild `root` and its subtree in `into`, taking the parts from `from`,
/// contents of templates included.
///
/// `None` when `root` is not a node of `from`, or is a document.
pub fn import_subtree(into: &mut Document, from: &Document, root: NodeKey) -> Option<NodeKey> {
    import_subtree_as(into, from, root, &mut HashMap::default())
}

/// The same, noting in `keys` which node of `into` each node of `from`
/// became, the contents of templates included: what a reader of a copy
/// needs to find in it a node it knows in the original.
pub fn import_subtree_as(
    into: &mut Document,
    from: &Document,
    root: NodeKey,
    keys: &mut HashMap<NodeKey, NodeKey>,
) -> Option<NodeKey> {
    // Template contents still to copy: from which fragment into which.
    let mut pending = Vec::new();
    let top = import_tree(into, from, root, &mut pending, keys)?;
    while let Some((source, target)) = pending.pop() {
        for child in from.children(source) {
            let copy = import_tree(into, from, child, &mut pending, keys)?;
            into.append_child(target, copy);
        }
    }
    Some(top)
}

fn import_tree(
    into: &mut Document,
    from: &Document,
    root: NodeKey,
    pending: &mut Vec<(NodeKey, NodeKey)>,
    keys: &mut HashMap<NodeKey, NodeKey>,
) -> Option<NodeKey> {
    let mut top = None;
    // The copies of the nodes the walk is inside of.
    let mut open = Vec::new();
    let mut whole = true;
    from.visit(root, |step| match step {
        Step::Enter(key) => {
            let Some(copy) = import_node(into, from, key) else {
                whole = false;
                return false;
            };
            keys.insert(key, copy);
            if let Some(source) = from.template_contents(key)
                && let Some(target) = into.ensure_template_contents(copy)
            {
                keys.insert(source, target);
                pending.push((source, target));
            }
            match open.last() {
                Some(parent) => into.append_child(*parent, copy),
                None => top = Some(copy),
            }
            open.push(copy);
            true
        }
        Step::Leave(_) => {
            open.pop();
            true
        }
    });
    top.filter(|_| whole)
}

/// Rebuild one node, without its children.
fn import_node(into: &mut Document, from: &Document, key: NodeKey) -> Option<NodeKey> {
    let node = from.node(key)?;
    Some(match node.kind {
        NodeKind::Element => {
            let data = from.element(key)?;
            let copy = into.create_element(data.name.clone());
            if let Some(copy_data) = into.element_mut(copy) {
                copy_data.attrs = data.attrs.clone();
            }
            copy
        }
        NodeKind::Text => into.create_text_node(from.data(key)?),
        NodeKind::Comment => into.create_comment(from.data(key)?),
        NodeKind::Fragment => into.create_document_fragment(),
        NodeKind::DocumentType => {
            let doctype = from.doctype(key)?;
            into.create_doctype(&doctype.name, &doctype.public_id, &doctype.system_id)
        }
        NodeKind::ProcessingInstruction => {
            let instruction = from.instruction(key)?;
            into.create_processing_instruction(&instruction.target, &instruction.data)
        }
        NodeKind::Document => return None,
    })
}

impl Document {
    /// A deep copy of `root` and its subtree, in this document. `None` when
    /// `root` is not a node of this document, or is the document itself.
    pub fn clone_subtree(&mut self, root: NodeKey) -> Option<NodeKey> {
        // A document cannot be read and written at once, so the copy makes
        // a stop in a document of its own.
        let mut scratch = Document::new();
        let lifted = import_subtree(&mut scratch, self, root)?;
        import_subtree(self, &scratch, lifted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{parse_html, to_html, to_inner_html};

    const PAGE: &str =
        "<!doctype html><html><body><p id=\"a\" class=\"x\">one<b>two</b></p></body></html>";

    fn by_id(document: &Document, id: &str) -> NodeKey {
        document
            .element_by_id(id)
            .unwrap_or_else(|| panic!("no #{id}"))
    }

    #[test]
    fn import_rebuilds_the_whole_subtree() {
        let source = parse_html(PAGE.as_bytes()).document;
        let before = to_html(&source, None);
        let mut target = Document::new();
        let body = target.create_element_html("body");
        target.append_child(target.document_node(), body);
        let copy = import_subtree(&mut target, &source, by_id(&source, "a")).expect("copy");
        target.append_child(body, copy);
        assert_eq!(
            to_inner_html(&target, body),
            "<p id=\"a\" class=\"x\">one<b>two</b></p>"
        );
        // The copy is connected in the target; the source keeps its own.
        assert!(target.is_connected(copy));
        assert!(source.is_connected(by_id(&source, "a")));
        // The source is as it was.
        assert_eq!(to_html(&source, None), before);
        assert_eq!(target.attribute(copy, "class"), Some("x"));
    }

    #[test]
    fn setting_a_parsed_attribute_replaces_it() {
        let mut document = parse_html(PAGE.as_bytes()).document;
        let paragraph = by_id(&document, "a");
        document.set_attribute_html(paragraph, "class", "y");
        document.set_attribute_html(paragraph, "lang", "fr");
        assert_eq!(document.attributes(paragraph).len(), 3);
        assert_eq!(document.attribute(paragraph, "class"), Some("y"));
        assert_eq!(document.attribute(paragraph, "lang"), Some("fr"));
        assert!(document.remove_attribute(paragraph, "class"));
        assert_eq!(document.attribute(paragraph, "class"), None);
        let names: Vec<&str> = document
            .attributes(paragraph)
            .iter()
            .map(|attribute| &*attribute.name.local)
            .collect();
        assert_eq!(names, ["id", "lang"], "removal keeps the others in order");
    }

    #[test]
    fn import_refuses_documents_and_foreign_keys() {
        let source = parse_html(PAGE.as_bytes()).document;
        let mut target = Document::new();
        let foreign = target.document_node();
        assert_eq!(
            import_subtree(&mut target, &source, source.document_node()),
            None
        );
        assert_eq!(import_subtree(&mut target, &source, foreign), None);
    }

    #[test]
    fn a_clone_is_independent_of_its_original() {
        let mut document = parse_html(PAGE.as_bytes()).document;
        let original = by_id(&document, "a");
        let clone = document.clone_subtree(original).expect("clone");
        let body = document.parent(original).expect("body");
        document.append_child(body, clone);
        document.set_attribute_html(clone, "class", "y");
        document.set_text_content(clone, "changed");
        assert_eq!(document.attribute(original, "class"), Some("x"));
        assert_eq!(document.text_content(original), "onetwo");
        assert_eq!(document.attribute(clone, "class"), Some("y"));
        assert_eq!(document.text_content(clone), "changed");
    }

    #[test]
    fn text_and_comments_copy_too() {
        let source = parse_html(b"<!-- note -->tail").document;
        let mut target = Document::new();
        let div = target.create_element_html("div");
        // The comment stays under the document; the text goes into the
        // implied `<body>`.
        let comment = source
            .children(source.document_node())
            .find(|child| source.kind(*child) == Some(NodeKind::Comment))
            .expect("comment");
        let body = source
            .elements_by_tag_name(source.document_node(), "body")
            .pop()
            .expect("body");
        let text = source.first_child(body).expect("text");
        assert_eq!(source.kind(text), Some(NodeKind::Text));
        for node in [comment, text] {
            let copy = import_subtree(&mut target, &source, node).expect("copy");
            target.append_child(div, copy);
        }
        assert_eq!(to_inner_html(&target, div), "<!-- note -->tail");
    }
}
