//! The document: every node of one page, the kind-specific stores, and the
//! tree operations on them.
//!
//! A document owns its nodes. Nothing outside a document keeps a node alive;
//! handles ([`NodeKey`]) are only valid while the node exists, and a stale
//! handle fails its generation check instead of resolving to the wrong node.

use crate::arena::{Arena, NULL, NodeKey};
use crate::node::{Node, NodeKind};
use html5ever::tendril::StrTendril;
use html5ever::tree_builder::QuirksMode;
use html5ever::{Attribute, LocalName, Namespace, QualName};

pub const HTML_NAMESPACE: &str = "http://www.w3.org/1999/xhtml";
pub const SVG_NAMESPACE: &str = "http://www.w3.org/2000/svg";
pub const MATHML_NAMESPACE: &str = "http://www.w3.org/1998/Math/MathML";

/// An HTML-namespace name with no prefix.
pub fn html_name(local: &str) -> QualName {
    QualName {
        prefix: None,
        ns: Namespace::from(HTML_NAMESPACE),
        local: LocalName::from(local),
    }
}

/// The name of an attribute in no namespace, as the parser and
/// `setAttribute` give it. Only elements are in the HTML namespace.
pub fn attribute_name(local: &str) -> QualName {
    QualName {
        prefix: None,
        ns: Namespace::default(),
        local: LocalName::from(local),
    }
}

/// Tag name and attributes of one element.
pub struct ElementData {
    pub name: QualName,
    pub attrs: Vec<Attribute>,
}

impl ElementData {
    #[inline]
    pub fn local_name(&self) -> &LocalName {
        &self.name.local
    }

    /// True for an HTML-namespace element with this local name.
    #[inline]
    pub fn is_html(&self, local: &str) -> bool {
        &*self.name.ns == HTML_NAMESPACE && &*self.name.local == local
    }

    pub fn attribute(&self, local: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|attr| &*attr.name.local == local)
            .map(|attr| &*attr.value)
    }

    /// Position of the attribute this name stands for, to replace it.
    fn position_of(&self, name: &QualName) -> Option<usize> {
        self.attrs
            .iter()
            .position(|attr| attr.name.local == name.local && attr.name.ns == name.ns)
    }
}

pub struct Doctype {
    pub name: StrTendril,
    pub public_id: StrTendril,
    pub system_id: StrTendril,
}

pub struct ProcessingInstruction {
    pub target: StrTendril,
    pub data: StrTendril,
}

/// A stop on the way through a tree. See [`Document::visit`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// At a node, before its children.
    Enter(NodeKey),
    /// At a node that was entered, after its children.
    Leave(NodeKey),
}

/// All the nodes of one page.
pub struct Document {
    nodes: Arena<Node>,
    elements: Arena<ElementData>,
    /// Character data: text, comment.
    strings: Arena<StrTendril>,
    instructions: Arena<ProcessingInstruction>,
    doctypes: Arena<Doctype>,
    quirks_mode: QuirksMode,
    /// Incremented by every mutation; lets caches know they are stale.
    version: u64,
    document: NodeKey,
    /// Each `<template>` that has contents, to the fragment holding them.
    templates: std::collections::HashMap<NodeKey, NodeKey>,
    /// The custom element names a script has defined.
    defined: std::collections::HashSet<String>,
}

impl Default for Document {
    fn default() -> Self {
        Self::new()
    }
}

/// Children of a node, in order.
pub struct Children<'d> {
    document: &'d Document,
    next: Option<NodeKey>,
}

impl Iterator for Children<'_> {
    type Item = NodeKey;

    fn next(&mut self) -> Option<NodeKey> {
        let node = self.next?;
        self.next = self.document.next_sibling(node);
        Some(node)
    }
}

/// The parent chain of a node, nearest first.
pub struct Ancestors<'d> {
    document: &'d Document,
    next: Option<NodeKey>,
}

impl Iterator for Ancestors<'_> {
    type Item = NodeKey;

    fn next(&mut self) -> Option<NodeKey> {
        let node = self.next?;
        self.next = self.document.parent(node);
        Some(node)
    }
}

/// Every node below a root, in tree order.
pub struct Subtree<'d> {
    document: &'d Document,
    root: NodeKey,
    next: Option<NodeKey>,
}

impl Iterator for Subtree<'_> {
    type Item = NodeKey;

    fn next(&mut self) -> Option<NodeKey> {
        let node = self.next?;
        self.next = self.document.following(node, self.root);
        Some(node)
    }
}

impl Document {
    pub fn new() -> Self {
        let mut nodes = Arena::new();
        let document = nodes.insert(Node::new(NodeKind::Document, NULL));
        Self {
            nodes,
            elements: Arena::new(),
            strings: Arena::new(),
            instructions: Arena::new(),
            doctypes: Arena::new(),
            templates: Default::default(),
            defined: Default::default(),
            quirks_mode: QuirksMode::NoQuirks,
            version: 0,
            document,
        }
    }

    // --------------------------------------------------------------- templates

    /// The fragment holding what is inside a `<template>`, if it has one.
    /// Its nodes are not children of the element.
    pub fn template_contents(&self, key: NodeKey) -> Option<NodeKey> {
        self.templates.get(&key).copied()
    }

    /// A fragment's template host participates in insertion cycle checks
    /// even though the fragment has no DOM parent.
    pub fn would_cycle(&self, child: NodeKey, mut parent: NodeKey) -> bool {
        if self.templates.is_empty() {
            return self.contains_node(child, parent);
        }
        loop {
            if child == parent {
                return true;
            }
            if let Some(next) = self.parent(parent) {
                parent = next;
            } else if self.kind(parent) == Some(NodeKind::Fragment)
                && let Some((host, _)) = self.templates.iter().find(|(_, root)| **root == parent)
            {
                parent = *host;
            } else {
                return false;
            }
        }
    }

    /// [`Document::template_contents`], made now if need be. `None` when
    /// `key` is not an HTML `<template>`.
    pub fn ensure_template_contents(&mut self, key: NodeKey) -> Option<NodeKey> {
        if !self.element(key)?.is_html("template") {
            return None;
        }
        if let Some(contents) = self.template_contents(key) {
            return Some(contents);
        }
        let contents = self.create_document_fragment();
        self.templates.insert(key, contents);
        Some(contents)
    }

    // --------------------------------------------------------- custom elements

    /// Record that a script has defined the custom element `name`.
    pub fn define_element(&mut self, name: String) {
        self.defined.insert(name);
    }

    /// What `:defined` matches: every element but a custom one that is still
    /// waiting for its definition.
    pub fn is_defined(&self, key: NodeKey) -> bool {
        self.element(key).is_some_and(|element| {
            let name: &str = &element.name.local;
            !name.contains('-') || self.defined.contains(name)
        })
    }

    // ---------------------------------------------------------------- queries

    /// The document node itself.
    #[inline]
    pub const fn document_node(&self) -> NodeKey {
        self.document
    }

    /// Number of live nodes.
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// The mutation counter. Changes whenever the tree or an attribute did.
    #[inline]
    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn kind(&self, key: NodeKey) -> Option<NodeKind> {
        self.nodes.get(key).map(|node| node.kind)
    }

    /// The node record itself.
    #[inline]
    pub fn node(&self, key: NodeKey) -> Option<&Node> {
        self.nodes.get(key)
    }

    #[inline]
    pub fn contains(&self, key: NodeKey) -> bool {
        self.nodes.contains(key)
    }

    #[inline]
    pub fn is_element(&self, key: NodeKey) -> bool {
        self.kind(key) == Some(NodeKind::Element)
    }

    #[inline]
    pub fn is_text(&self, key: NodeKey) -> bool {
        self.kind(key) == Some(NodeKind::Text)
    }

    fn link(&self, key: NodeKey, get: fn(&Node) -> u32) -> Option<NodeKey> {
        let index = get(self.nodes.get(key)?);
        self.nodes.key_at(index)
    }

    pub fn parent(&self, key: NodeKey) -> Option<NodeKey> {
        self.link(key, |node| node.parent)
    }

    pub fn first_child(&self, key: NodeKey) -> Option<NodeKey> {
        self.link(key, |node| node.first_child)
    }

    pub fn last_child(&self, key: NodeKey) -> Option<NodeKey> {
        self.link(key, |node| node.last_child)
    }

    pub fn next_sibling(&self, key: NodeKey) -> Option<NodeKey> {
        self.link(key, |node| node.next_sibling)
    }

    pub fn prev_sibling(&self, key: NodeKey) -> Option<NodeKey> {
        self.link(key, |node| node.prev_sibling)
    }

    pub fn children(&self, key: NodeKey) -> Children<'_> {
        Children {
            document: self,
            next: self.first_child(key),
        }
    }

    pub fn ancestors(&self, key: NodeKey) -> Ancestors<'_> {
        Ancestors {
            document: self,
            next: self.parent(key),
        }
    }

    pub fn subtree(&self, root: NodeKey) -> Subtree<'_> {
        Subtree {
            document: self,
            root,
            next: self.first_child(root),
        }
    }

    /// Go through `root` and all below it, calling `at` before and after the
    /// children of each node. Where `at` answers `false` on entering, the
    /// children are passed over and the node is not left.
    ///
    /// Scripts can nest nodes without end, so this keeps no stack.
    pub fn visit(&self, root: NodeKey, mut at: impl FnMut(Step) -> bool) {
        let mut node = root;
        loop {
            if at(Step::Enter(node)) {
                if let Some(child) = self.first_child(node) {
                    node = child;
                    continue;
                }
                at(Step::Leave(node));
            }
            loop {
                if node == root {
                    return;
                }
                if let Some(sibling) = self.next_sibling(node) {
                    node = sibling;
                    break;
                }
                let Some(parent) = self.parent(node) else {
                    return;
                };
                node = parent;
                at(Step::Leave(node));
            }
        }
    }

    pub fn child_count(&self, key: NodeKey) -> usize {
        self.children(key).count()
    }

    /// The child at `position`, or `None` if out of range.
    pub fn child_at(&self, key: NodeKey, position: usize) -> Option<NodeKey> {
        self.children(key).nth(position)
    }

    /// The element child elements of `key`, in order.
    pub fn child_elements(&self, key: NodeKey) -> impl Iterator<Item = NodeKey> + '_ {
        self.children(key).filter(|child| self.is_element(*child))
    }

    /// The node after `node` in tree order, staying below `root`.
    fn following(&self, node: NodeKey, root: NodeKey) -> Option<NodeKey> {
        if let Some(child) = self.first_child(node) {
            return Some(child);
        }
        let mut current = node;
        loop {
            if current == root {
                return None;
            }
            if let Some(sibling) = self.next_sibling(current) {
                return Some(sibling);
            }
            current = self.parent(current)?;
        }
    }

    /// Whether `key` is in the tree whose root is the document node.
    pub fn is_connected(&self, key: NodeKey) -> bool {
        self.ancestors(key)
            .any(|ancestor| ancestor == self.document)
    }

    /// Whether `ancestor` is `key` or lies on its parent chain.
    pub fn contains_node(&self, ancestor: NodeKey, key: NodeKey) -> bool {
        key == ancestor
            || (self.first_child(ancestor).is_some()
                && self.ancestors(key).any(|candidate| candidate == ancestor))
    }

    /// The document's element, normally `<html>`.
    pub fn document_element(&self) -> Option<NodeKey> {
        self.children(self.document)
            .find(|child| self.is_element(*child))
    }

    /// The first connected element with this `id`.
    pub fn element_by_id(&self, id: &str) -> Option<NodeKey> {
        self.subtree(self.document)
            .find(|node| self.is_element(*node) && self.attribute(*node, "id") == Some(id))
    }

    /// Elements below `root` (including it) with this HTML tag name.
    pub fn elements_by_tag_name(&self, root: NodeKey, local: &str) -> Vec<NodeKey> {
        let mut found = Vec::new();
        if self.is_html_element(root, local) {
            found.push(root);
        }
        found.extend(
            self.subtree(root)
                .filter(|node| self.is_html_element(*node, local)),
        );
        found
    }

    // -------------------------------------------------------------- kind data

    pub fn element(&self, key: NodeKey) -> Option<&ElementData> {
        let node = self.nodes.get(key)?;
        if node.kind != NodeKind::Element {
            return None;
        }
        self.elements.get_at(node.data)
    }

    pub fn element_mut(&mut self, key: NodeKey) -> Option<&mut ElementData> {
        let node = self.nodes.get(key)?;
        if node.kind != NodeKind::Element {
            return None;
        }
        self.elements.get_mut_at(node.data)
    }

    pub fn local_name(&self, key: NodeKey) -> Option<&LocalName> {
        self.element(key).map(|element| &element.name.local)
    }

    pub fn namespace(&self, key: NodeKey) -> Option<&Namespace> {
        self.element(key).map(|element| &element.name.ns)
    }

    /// Whether `key` is an HTML-namespace element with this local name.
    pub fn is_html_element(&self, key: NodeKey, local: &str) -> bool {
        self.element(key)
            .is_some_and(|element| element.is_html(local))
    }

    pub fn attributes(&self, key: NodeKey) -> &[Attribute] {
        self.element(key).map_or(&[], |element| &element.attrs)
    }

    pub fn attribute(&self, key: NodeKey, local: &str) -> Option<&str> {
        self.element(key)?.attribute(local)
    }

    pub fn attribute_in_namespace(
        &self,
        key: NodeKey,
        namespace: &str,
        local: &str,
    ) -> Option<&str> {
        self.element(key)?
            .attrs
            .iter()
            .find(|attr| &*attr.name.ns == namespace && &*attr.name.local == local)
            .map(|attr| &*attr.value)
    }

    pub fn has_attribute(&self, key: NodeKey, local: &str) -> bool {
        self.attribute(key, local).is_some()
    }

    /// The `id` attribute, trimmed, as CSS and `getElementById` see it.
    pub fn id(&self, key: NodeKey) -> Option<&str> {
        self.attribute(key, "id").map(str::trim)
    }

    /// The `class` attribute split on ASCII whitespace.
    pub fn classes<'d>(&'d self, key: NodeKey) -> impl DoubleEndedIterator<Item = &'d str> + 'd {
        self.attribute(key, "class")
            .unwrap_or("")
            .split_ascii_whitespace()
    }

    /// Character data of a text, comment or processing-instruction node.
    pub fn data(&self, key: NodeKey) -> Option<&str> {
        let node = self.nodes.get(key)?;
        match node.kind {
            NodeKind::Text | NodeKind::Comment => Some(self.strings.get_at(node.data)?),
            NodeKind::ProcessingInstruction => Some(&self.instructions.get_at(node.data)?.data),
            _ => None,
        }
    }

    pub fn doctype(&self, key: NodeKey) -> Option<&Doctype> {
        let node = self.nodes.get(key)?;
        if node.kind != NodeKind::DocumentType {
            return None;
        }
        self.doctypes.get_at(node.data)
    }

    pub fn instruction(&self, key: NodeKey) -> Option<&ProcessingInstruction> {
        let node = self.nodes.get(key)?;
        if node.kind != NodeKind::ProcessingInstruction {
            return None;
        }
        self.instructions.get_at(node.data)
    }

    pub fn quirks_mode(&self) -> QuirksMode {
        self.quirks_mode
    }

    // -------------------------------------------------------------- text

    /// The `textContent` of a node.
    pub fn text_content(&self, key: NodeKey) -> String {
        match self.kind(key) {
            Some(kind) if kind.is_character_data() => {
                return self.data(key).unwrap_or("").to_owned();
            }
            Some(NodeKind::Element | NodeKind::Document | NodeKind::Fragment) => {}
            _ => return String::new(),
        }
        let mut text = String::new();
        for node in self.subtree(key) {
            if self.is_text(node)
                && let Some(data) = self.data(node)
            {
                text.push_str(data);
            }
        }
        text
    }

    // ------------------------------------------------------------- creation

    fn allocate(&mut self, kind: NodeKind, data: u32) -> NodeKey {
        self.version += 1;
        self.nodes.insert(Node::new(kind, data))
    }

    pub fn create_element(&mut self, name: QualName) -> NodeKey {
        let data = self.elements.insert(ElementData {
            name,
            attrs: Vec::new(),
        });
        self.allocate(NodeKind::Element, data.index)
    }

    pub fn create_element_html(&mut self, local: &str) -> NodeKey {
        self.create_element(html_name(local))
    }

    pub fn create_text_node(&mut self, data: &str) -> NodeKey {
        let data = self.strings.insert(StrTendril::from_slice(data));
        self.allocate(NodeKind::Text, data.index)
    }

    pub fn create_comment(&mut self, data: &str) -> NodeKey {
        let data = self.strings.insert(StrTendril::from_slice(data));
        self.allocate(NodeKind::Comment, data.index)
    }

    pub fn create_document_fragment(&mut self) -> NodeKey {
        self.allocate(NodeKind::Fragment, NULL)
    }

    pub fn create_processing_instruction(&mut self, target: &str, data: &str) -> NodeKey {
        let data = self.instructions.insert(ProcessingInstruction {
            target: StrTendril::from_slice(target),
            data: StrTendril::from_slice(data),
        });
        self.allocate(NodeKind::ProcessingInstruction, data.index)
    }

    pub fn create_doctype(&mut self, name: &str, public_id: &str, system_id: &str) -> NodeKey {
        let data = self.doctypes.insert(Doctype {
            name: StrTendril::from_slice(name),
            public_id: StrTendril::from_slice(public_id),
            system_id: StrTendril::from_slice(system_id),
        });
        self.allocate(NodeKind::DocumentType, data.index)
    }

    // ------------------------------------------------------------ mutation

    /// Replace character data.
    pub fn set_data(&mut self, key: NodeKey, data: &str) {
        let Some(node) = self.nodes.get(key) else {
            return;
        };
        let store = node.data;
        match node.kind {
            NodeKind::Text | NodeKind::Comment => {
                let Some(value) = self.strings.get_mut_at(store) else {
                    return;
                };
                *value = StrTendril::from_slice(data);
            }
            NodeKind::ProcessingInstruction => {
                let Some(value) = self.instructions.get_mut_at(store) else {
                    return;
                };
                value.data = StrTendril::from_slice(data);
            }
            _ => return,
        }
        self.version += 1;
    }

    fn set_link(&mut self, index: u32, set: impl FnOnce(&mut Node)) {
        if index == NULL {
            return;
        }
        if let Some(node) = self.nodes.get_mut_at(index) {
            set(node);
        }
    }

    /// Cut `key` out of its parent, if it has one.
    fn detach(&mut self, key: NodeKey) {
        let Some(node) = self.nodes.get(key) else {
            return;
        };
        let (parent, prev, next) = (node.parent, node.prev_sibling, node.next_sibling);
        if parent != NULL {
            if prev != NULL {
                self.set_link(prev, |node| node.next_sibling = next);
            } else {
                self.set_link(parent, |node| node.first_child = next);
            }
            if next != NULL {
                self.set_link(next, |node| node.prev_sibling = prev);
            } else {
                self.set_link(parent, |node| node.last_child = prev);
            }
            self.version += 1;
        }
        self.set_link(key.index, |node| {
            node.parent = NULL;
            node.prev_sibling = NULL;
            node.next_sibling = NULL;
        });
    }

    /// Make `child` the last child of `parent`, removing it from any previous
    /// parent.
    pub fn append_child(&mut self, parent: NodeKey, child: NodeKey) {
        self.detach(child);
        if !self.nodes.contains(parent) || !self.nodes.contains(child) || parent == child {
            return;
        }
        let last = self.nodes.get(parent).map_or(NULL, |node| node.last_child);
        if last != NULL {
            self.set_link(last, |node| node.next_sibling = child.index);
        } else {
            self.set_link(parent.index, |node| node.first_child = child.index);
        }
        self.set_link(parent.index, |node| node.last_child = child.index);
        self.set_link(child.index, |node| {
            node.parent = parent.index;
            node.prev_sibling = last;
            node.next_sibling = NULL;
        });
        self.version += 1;
    }

    /// Insert `child` into `parent` right before `ref_child`, or as the last
    /// child when `ref_child` is `None`.
    pub fn insert_before(&mut self, parent: NodeKey, child: NodeKey, ref_child: Option<NodeKey>) {
        let Some(ref_child) = ref_child else {
            return self.append_child(parent, child);
        };
        // Before itself is where it already is.
        if ref_child == child {
            return;
        }
        self.detach(child);
        if !self.nodes.contains(parent)
            || !self.nodes.contains(child)
            || !self.nodes.contains(ref_child)
            || self.parent(ref_child) != Some(parent)
        {
            return;
        }
        let prev = self
            .nodes
            .get(ref_child)
            .map_or(NULL, |node| node.prev_sibling);
        if prev != NULL {
            self.set_link(prev, |node| node.next_sibling = child.index);
        } else {
            self.set_link(parent.index, |node| node.first_child = child.index);
        }
        self.set_link(ref_child.index, |node| node.prev_sibling = child.index);
        self.set_link(child.index, |node| {
            node.parent = parent.index;
            node.prev_sibling = prev;
            node.next_sibling = ref_child.index;
        });
        self.version += 1;
    }

    /// Remove `key` from its parent. The node itself stays alive.
    pub fn remove(&mut self, key: NodeKey) {
        self.detach(key);
    }

    /// Move every child of `from` to the end of `to`, keeping their order.
    pub fn reparent_children(&mut self, from: NodeKey, to: NodeKey) {
        while let Some(child) = self.first_child(from) {
            self.append_child(to, child);
        }
    }

    /// Remove every child of `key`.
    pub fn clear_children(&mut self, key: NodeKey) {
        while let Some(child) = self.first_child(key) {
            self.detach(child);
        }
    }

    /// Append text to `parent`, merging into a trailing text node.
    pub fn append_text(&mut self, parent: NodeKey, text: &str) {
        if let Some(last) = self.last_child(parent)
            && self.is_text(last)
            && let Some(store) = self.nodes.get(last).map(|node| node.data)
            && let Some(value) = self.strings.get_mut_at(store)
        {
            value.push_slice(text);
            self.version += 1;
            return;
        }
        let text_node = self.create_text_node(text);
        self.append_child(parent, text_node);
    }

    /// Replace the content of `key` with a single text node.
    pub fn set_text_content(&mut self, key: NodeKey, text: &str) {
        match self.kind(key) {
            Some(kind) if kind.is_character_data() => return self.set_data(key, text),
            Some(NodeKind::Element | NodeKind::Document | NodeKind::Fragment) => {}
            _ => return,
        }
        self.clear_children(key);
        if !text.is_empty() {
            let text_node = self.create_text_node(text);
            self.append_child(key, text_node);
        }
    }

    /// Set an attribute, replacing any attribute with the same name.
    pub fn set_attribute(&mut self, key: NodeKey, name: QualName, value: &str) {
        let value = StrTendril::from_slice(value);
        let Some(element) = self.element_mut(key) else {
            return;
        };
        match element.position_of(&name) {
            Some(position) => element.attrs[position].value = value,
            None => element.attrs.push(Attribute { name, value }),
        }
        self.version += 1;
    }

    pub fn set_attribute_html(&mut self, key: NodeKey, local: &str, value: &str) {
        self.set_attribute(key, attribute_name(local), value);
    }

    /// Remove the attribute with this local name. Returns whether there was
    /// one.
    pub fn remove_attribute(&mut self, key: NodeKey, local: &str) -> bool {
        let Some(element) = self.element_mut(key) else {
            return false;
        };
        let Some(position) = element
            .attrs
            .iter()
            .position(|attr| &*attr.name.local == local)
        else {
            return false;
        };
        // Removing keeps the others in document order, which the
        // serializer and `getAttributeNames` show.
        element.attrs.remove(position);
        self.version += 1;
        true
    }

    /// Remove the attribute at `position`, of the ones [`Document::attributes`]
    /// lists. Returns whether there was one.
    pub fn remove_attribute_at(&mut self, key: NodeKey, position: usize) -> bool {
        let Some(element) = self.element_mut(key) else {
            return false;
        };
        if position >= element.attrs.len() {
            return false;
        }
        element.attrs.remove(position);
        self.version += 1;
        true
    }

    /// Change the value of the attribute at `position`.
    pub fn set_attribute_value_at(&mut self, key: NodeKey, position: usize, value: &str) {
        let Some(element) = self.element_mut(key) else {
            return;
        };
        let Some(attribute) = element.attrs.get_mut(position) else {
            return;
        };
        attribute.value = StrTendril::from_slice(value);
        self.version += 1;
    }

    /// Record the document's quirks mode, decided by the parser.
    pub fn set_quirks_mode(&mut self, mode: QuirksMode) {
        self.quirks_mode = mode;
    }
}

impl Document {
    /// Free a node's record once nothing refers to it. Only valid for a
    /// detached node without children.
    pub fn free(&mut self, key: NodeKey) -> bool {
        let Some(node) = self.nodes.get(key) else {
            return false;
        };
        if node.parent != NULL || node.first_child != NULL {
            return false;
        }
        let (kind, store) = (node.kind, node.data);
        if self.nodes.remove(key).is_none() {
            return false;
        }
        self.templates.remove(&key);
        match kind {
            NodeKind::Element => {
                self.elements.remove_at(store);
            }
            NodeKind::Text | NodeKind::Comment => {
                self.strings.remove_at(store);
            }
            NodeKind::ProcessingInstruction => {
                self.instructions.remove_at(store);
            }
            NodeKind::DocumentType => {
                self.doctypes.remove_at(store);
            }
            NodeKind::Document | NodeKind::Fragment => {}
        }
        true
    }
}
