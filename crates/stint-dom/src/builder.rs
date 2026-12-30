//! html5ever tree sink: turns tokens into nodes of a [`Document`].
//!
//! html5ever gives its sink no "script is ready" hook, so the builder only
//! records the `<script>` elements it creates, in order. The loader decides
//! where to pause with [`crate::script_boundary`].

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
use std::borrow::Cow;
use std::cell::{Cell, RefCell};

use html5ever::tendril::stream::Utf8LossyDecoder;
use html5ever::tendril::{ByteTendril, StrTendril, TendrilSink};
use html5ever::tree_builder::{ElemName, ElementFlags, NodeOrText, QuirksMode, TreeSink};
use html5ever::{Attribute, LocalName, Namespace, QualName};

use crate::arena::NodeKey;
use crate::document::{Document, HTML_NAMESPACE};
use crate::guard::GuardedParser;

/// An element name that owns its atoms, so it can leave a `RefCell`.
#[derive(Debug, Clone)]
pub struct OwnedElemName {
    name: QualName,
}

impl ElemName for OwnedElemName {
    fn ns(&self) -> &Namespace {
        &self.name.ns
    }

    fn local_name(&self) -> &LocalName {
        &self.name.local
    }
}

/// The result of parsing a document.
pub struct ParsedDocument {
    pub document: Document,
    /// `<script>` elements the parser created, in document order.
    pub scripts: Vec<NodeKey>,
    /// Scripts the parser marked as already started; they never run.
    pub started: HashSet<NodeKey>,
    /// Nodes inside a `<template>`'s content. Nothing here runs.
    pub inert: HashSet<NodeKey>,
    pub parse_errors: usize,
}

/// Builds a [`Document`] from html5ever's tree construction steps.
pub struct HtmlBuilder {
    document: RefCell<Document>,
    /// The content fragments with their elements, to recognise inserts into
    /// them.
    fragments: RefCell<HashMap<NodeKey, NodeKey>>,
    /// The node put in the tree last, which is about where the parser is.
    last: Cell<NodeKey>,
    scripts: RefCell<Vec<NodeKey>>,
    started: RefCell<HashSet<NodeKey>>,
    /// Script elements whose end tag the parser has seen, so whose text is
    /// whole.
    closed: RefCell<HashSet<NodeKey>>,
    inert: RefCell<HashSet<NodeKey>>,
    quirks: Cell<QuirksMode>,
    errors: Cell<usize>,
}

impl Default for HtmlBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl HtmlBuilder {
    pub fn new() -> Self {
        Self::on(Document::new())
    }

    /// Build in a document there is already, which has nothing in it.
    fn on(document: Document) -> Self {
        Self {
            last: Cell::new(document.document_node()),
            document: RefCell::new(document),
            fragments: RefCell::new(HashMap::default()),
            scripts: RefCell::new(Vec::new()),
            started: RefCell::new(HashSet::default()),
            closed: RefCell::new(HashSet::default()),
            inert: RefCell::new(HashSet::default()),
            quirks: Cell::new(QuirksMode::NoQuirks),
            errors: Cell::new(0),
        }
    }

    /// How deep in the tree the parser is, contents of templates included.
    pub(crate) fn depth(&self) -> usize {
        let document = self.document.borrow();
        let fragments = self.fragments.borrow();
        let mut depth = 0;
        let mut node = self.last.get();
        while let Some(above) = document
            .parent(node)
            .or_else(|| fragments.get(&node).copied())
        {
            node = above;
            depth += 1;
        }
        depth
    }

    /// Number of `<script>` elements created so far.
    pub fn script_count(&self) -> usize {
        self.scripts.borrow().len()
    }

    /// The script at `position` in creation order.
    pub fn script_at(&self, position: usize) -> Option<NodeKey> {
        self.scripts.borrow().get(position).copied()
    }

    /// Whether the parser marked `script` as already started, so it never
    /// runs.
    pub fn is_started(&self, script: NodeKey) -> bool {
        self.started.borrow().contains(&script)
    }

    /// Whether the parser has seen `script`'s end tag, which is when its
    /// text is whole. A loader that pauses at `</script` asks this before
    /// running one.
    pub fn is_closed(&self, script: NodeKey) -> bool {
        self.closed.borrow().contains(&script)
    }

    /// Whether `key` is inside a `<template>`'s content, where nothing runs.
    pub fn is_inert(&self, key: NodeKey) -> bool {
        self.inert.borrow().contains(&key)
    }

    fn note_insert(&self, parent: NodeKey, child: NodeKey) {
        self.last.set(child);
        if self.fragments.borrow().contains_key(&parent) {
            self.inert.borrow_mut().insert(child);
        }
    }
}

impl TreeSink for HtmlBuilder {
    type Handle = NodeKey;
    type Output = ParsedDocument;
    type ElemName<'a> = OwnedElemName;

    fn finish(self) -> ParsedDocument {
        let mut document = self.document.into_inner();
        document.set_quirks_mode(self.quirks.get());
        ParsedDocument {
            document,
            scripts: self.scripts.into_inner(),
            started: self.started.into_inner(),
            inert: self.inert.into_inner(),
            parse_errors: self.errors.get(),
        }
    }

    fn parse_error(&self, _msg: Cow<'static, str>) {
        self.errors.set(self.errors.get() + 1);
    }

    fn get_document(&self) -> NodeKey {
        self.document.borrow().document_node()
    }

    fn elem_name(&self, target: &NodeKey) -> OwnedElemName {
        let document = self.document.borrow();
        let element = document
            .element(*target)
            .expect("elem_name on a non-element node");
        OwnedElemName {
            name: element.name.clone(),
        }
    }

    fn create_element(
        &self,
        name: QualName,
        attrs: Vec<Attribute>,
        _flags: ElementFlags,
    ) -> NodeKey {
        let is_script = &*name.ns == HTML_NAMESPACE && &*name.local == "script";
        let key = {
            let mut document = self.document.borrow_mut();
            let key = document.create_element(name);
            if let Some(element) = document.element_mut(key) {
                element.attrs = attrs;
            }
            key
        };
        if is_script {
            self.scripts.borrow_mut().push(key);
        }
        key
    }

    fn create_comment(&self, text: StrTendril) -> NodeKey {
        self.document.borrow_mut().create_comment(&text)
    }

    fn create_pi(&self, target: StrTendril, data: StrTendril) -> NodeKey {
        self.document
            .borrow_mut()
            .create_processing_instruction(&target, &data)
    }

    fn append(&self, parent: &NodeKey, child: NodeOrText<NodeKey>) {
        match child {
            NodeOrText::AppendNode(node) => {
                self.document.borrow_mut().append_child(*parent, node);
                self.note_insert(*parent, node);
            }
            NodeOrText::AppendText(text) => {
                self.document.borrow_mut().append_text(*parent, &text);
            }
        }
    }

    /// Foster parenting: when the table has a parent, the text goes right
    /// before it; in a fragment there is no such parent, so it goes to the
    /// last child of the fallback element.
    fn append_based_on_parent_node(
        &self,
        element: &NodeKey,
        prev_element: &NodeKey,
        child: NodeOrText<NodeKey>,
    ) {
        let has_parent = self.document.borrow().parent(*element).is_some();
        if has_parent {
            self.append_before_sibling(element, child);
        } else {
            self.append(prev_element, child);
        }
    }

    fn append_doctype_to_document(
        &self,
        name: StrTendril,
        public_id: StrTendril,
        system_id: StrTendril,
    ) {
        let mut document = self.document.borrow_mut();
        let root = document.document_node();
        let doctype = document.create_doctype(&name, &public_id, &system_id);
        document.append_child(root, doctype);
    }

    fn mark_script_already_started(&self, node: &NodeKey) {
        self.started.borrow_mut().insert(*node);
    }

    fn pop(&self, node: &NodeKey) {
        if self.scripts.borrow().contains(node) {
            self.closed.borrow_mut().insert(*node);
        }
    }

    fn get_template_contents(&self, target: &NodeKey) -> NodeKey {
        let mut document = self.document.borrow_mut();
        // The parser only asks this of a template.
        let Some(contents) = document.ensure_template_contents(*target) else {
            return *target;
        };
        self.fragments.borrow_mut().insert(contents, *target);
        contents
    }

    fn same_node(&self, x: &NodeKey, y: &NodeKey) -> bool {
        x == y
    }

    fn set_quirks_mode(&self, mode: QuirksMode) {
        self.quirks.set(mode);
    }

    fn append_before_sibling(&self, sibling: &NodeKey, new_node: NodeOrText<NodeKey>) {
        let mut document = self.document.borrow_mut();
        let Some(parent) = document.parent(*sibling) else {
            return;
        };
        match new_node {
            NodeOrText::AppendNode(node) => {
                document.insert_before(parent, node, Some(*sibling));
                drop(document);
                self.note_insert(parent, node);
            }
            NodeOrText::AppendText(text) => {
                if let Some(previous) = document.prev_sibling(*sibling)
                    && document.is_text(previous)
                {
                    let mut merged = String::from(document.data(previous).unwrap_or(""));
                    merged.push_str(&text);
                    document.set_data(previous, &merged);
                    return;
                }
                let node = document.create_text_node(&text);
                document.insert_before(parent, node, Some(*sibling));
            }
        }
    }

    fn add_attrs_if_missing(&self, target: &NodeKey, attrs: Vec<Attribute>) {
        let mut document = self.document.borrow_mut();
        let Some(element) = document.element_mut(*target) else {
            return;
        };
        for attr in attrs {
            let exists = element
                .attrs
                .iter()
                .any(|existing| existing.name == attr.name);
            if !exists {
                element.attrs.push(attr);
            }
        }
    }

    fn remove_from_parent(&self, target: &NodeKey) {
        self.document.borrow_mut().remove(*target);
    }

    fn reparent_children(&self, node: &NodeKey, new_parent: &NodeKey) {
        self.document
            .borrow_mut()
            .reparent_children(*node, *new_parent);
    }
}

/// A streaming HTML parser that owns its builder.
pub struct HtmlParser {
    inner: Utf8LossyDecoder<GuardedParser>,
}

impl Default for HtmlParser {
    fn default() -> Self {
        Self::new()
    }
}

impl HtmlParser {
    pub fn new() -> Self {
        Self {
            inner: Utf8LossyDecoder::new(GuardedParser::document(HtmlBuilder::new())),
        }
    }

    /// Parse into `document` anew. The nodes it had stay alive, outside of
    /// the tree.
    pub fn again(mut document: Document) -> Self {
        document.clear_children(document.document_node());
        Self {
            inner: Utf8LossyDecoder::new(GuardedParser::document(HtmlBuilder::on(document))),
        }
    }

    /// The builder receiving the tree construction steps.
    pub fn builder(&self) -> &HtmlBuilder {
        self.inner.inner_sink.builder()
    }

    /// Borrow the document as built so far. The parser holds no borrow of
    /// its own between feeds, which is when scripts run.
    pub fn with_document<R>(&self, f: impl FnOnce(&Document) -> R) -> R {
        f(&self.builder().document.borrow())
    }

    /// Borrow the document as built so far, to change it.
    pub fn with_document_mut<R>(&mut self, f: impl FnOnce(&mut Document) -> R) -> R {
        f(&mut self.builder().document.borrow_mut())
    }

    /// Feed one chunk of bytes. Chunks may split text anywhere, including
    /// inside a multi-byte character or a tag.
    pub fn feed(&mut self, chunk: &[u8]) {
        self.inner.process(ByteTendril::from_slice(chunk));
    }

    /// Finish parsing and return the document.
    pub fn finish(self) -> ParsedDocument {
        self.inner.finish()
    }
}

/// Parse in the target element's context. Fragment nodes belong to
/// the synthetic html root, without the implied head/body of a document.
pub fn fragment(name: QualName, input: &str) -> Document {
    GuardedParser::fragment(HtmlBuilder::new(), name)
        .one(input)
        .document
}

/// Parse a complete document in one call.
pub fn parse_html(input: &[u8]) -> ParsedDocument {
    let mut parser = HtmlParser::new();
    parser.feed(input);
    parser.finish()
}

/// Take a document built from `html` and leave the parse metadata behind.
#[cfg(test)]
pub(crate) fn parse_document_only(html: &str) -> Document {
    parse_html(html.as_bytes()).document
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node::NodeKind;
    use crate::serialize::to_html;

    fn html_of(input: &str) -> String {
        to_html(&parse_document_only(input), None)
    }

    fn tree(input: &str) -> String {
        let document = parse_document_only(input);
        let mut out = String::new();
        fn walk(document: &Document, node: NodeKey, depth: usize, out: &mut String) {
            let kind = document.kind(node).unwrap();
            let label = match kind {
                NodeKind::Element => format!("<{}>", document.local_name(node).unwrap()),
                NodeKind::Text => format!("\"{}\"", document.data(node).unwrap().trim()),
                NodeKind::Comment => "<!-- -->".to_owned(),
                NodeKind::DocumentType => "<!doctype>".to_owned(),
                other => format!("{other:?}"),
            };
            out.push_str(&"  ".repeat(depth));
            out.push_str(&label);
            out.push('\n');
            for child in document.children(node) {
                walk(document, child, depth + 1, out);
            }
        }
        walk(&document, document.document_node(), 0, &mut out);
        out
    }

    #[test]
    fn builds_the_implied_structure() {
        assert_eq!(
            tree("<p>Hello <b>world</b>!"),
            "Document\n  <html>\n    <head>\n    <body>\n      <p>\n        \"Hello\"\n        <b>\n          \"world\"\n        \"!\"\n"
        );
    }

    #[test]
    fn serializes_back() {
        // Boolean attributes serialize as `name=""`, as in browsers.
        assert_eq!(
            html_of(
                "<!doctype html><html><head><title>T</title></head><body class='a' id=\"x\"><br><input disabled value='v&q'></body></html>"
            ),
            "<!DOCTYPE html><html><head><title>T</title></head><body class=\"a\" id=\"x\"><br><input disabled=\"\" value=\"v&amp;q\"></body></html>"
        );
    }

    #[test]
    fn foster_parents_text_before_the_table() {
        // Stray text inside a table is foster-parented before it.
        assert_eq!(
            html_of("<table><tr><td>cell</td></tr>stray<tr><td>2</td></tr></table>"),
            "<html><head></head><body>stray<table><tbody><tr><td>cell</td></tr><tr><td>2</td></tr></tbody></table></body></html>"
        );
    }

    #[test]
    fn merges_adjacent_text() {
        let document = parse_document_only("<div>a<b></b>b</div>");
        let div = document.elements_by_tag_name(document.document_node(), "div")[0];
        let texts: Vec<_> = document
            .children(div)
            .filter(|child| document.is_text(*child))
            .map(|child| document.data(child).unwrap().to_owned())
            .collect();
        assert_eq!(texts, vec!["a", "b"]);
        assert_eq!(document.text_content(div), "ab");
    }

    #[test]
    fn records_scripts_in_order_and_template_content_is_inert() {
        let parsed = parse_html(
            br#"<body><script>1</script><template><script>2</script></template><script src="x"></script>"#,
        );
        assert_eq!(parsed.scripts.len(), 3);
        assert!(!parsed.inert.is_empty(), "the template's script is inert");
        // The inline text of the third script is empty.
        let texts: Vec<_> = parsed
            .scripts
            .iter()
            .map(|script| parsed.document.text_content(*script))
            .collect();
        assert_eq!(texts, ["1", "2", ""]);
    }

    #[test]
    fn feeds_chunks_split_anywhere() {
        let input = "<!doctype html><html><body><p>héllo wörld <a href='/x'>link</a> ünïcode ✓</p></body></html>";
        let mut parser = HtmlParser::new();
        for byte in input.as_bytes() {
            parser.feed(&[*byte]);
        }
        let whole = parse_html(input.as_bytes());
        assert_eq!(
            to_html(&parser.finish().document, None),
            to_html(&whole.document, None)
        );
    }

    #[test]
    fn sets_quirks_mode() {
        assert_eq!(
            parse_html(b"<div>").document.quirks_mode(),
            QuirksMode::Quirks
        );
        assert_eq!(
            parse_html(b"<!doctype html><div>").document.quirks_mode(),
            QuirksMode::NoQuirks
        );
    }
}
