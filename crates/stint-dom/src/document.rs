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
    templates: rustc_hash::FxHashMap<NodeKey, NodeKey>,
    /// The custom element names a script has defined, each with the
    /// attributes its elements are to hear about.
    defined: rustc_hash::FxHashMap<String, Vec<String>>,
    /// The element that has the focus, the popovers that are open and the
    /// dialogs that are modal.
    marks: Vec<(NodeKey, Mark)>,
    /// The `style` and `link` elements made so far, and how often what one
    /// says has changed.
    styles: Vec<NodeKey>,
    restyled: u64,
    /// The last changes of an attribute that few selectors ask about, each
    /// with the version it made, and the version of the last other change.
    quiet: std::collections::VecDeque<(u64, NodeKey, LocalName)>,
    matched: u64,
    /// Whether each change of an attribute is noted, for the observers.
    noting: bool,
    /// The changes noted since they were last taken.
    noted: Vec<AttributeChange>,
    /// The changes that custom elements are to hear about at once.
    reactions: Vec<AttributeChange>,
}

/// How many changes of `style` and the like are remembered.
const MAX_QUIET: usize = 32;

/// Whether an element of this name brings a stylesheet.
fn is_style(name: &QualName) -> bool {
    matches!(&*name.local, "style" | "link")
}

/// A state of an element that selectors ask about and no attribute shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// It has the focus.
    Focus,
    /// It is a popover that is open.
    Popover,
    /// It is a dialog that was opened as a modal one.
    Modal,
}

/// An attribute that was set or removed, and what it was until then.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttributeChange {
    pub element: NodeKey,
    pub local: String,
    /// Empty for none.
    pub namespace: String,
    pub old: Option<String>,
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
            marks: Vec::new(),
            styles: Vec::new(),
            restyled: 0,
            quiet: Default::default(),
            matched: 0,
            noting: false,
            noted: Vec::new(),
            reactions: Vec::new(),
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

    /// Record that a script has defined the custom element `name`, whose
    /// elements are to hear when one of the `observed` attributes changes.
    pub fn define_element(&mut self, name: String, observed: Vec<String>) {
        self.defined.insert(name, observed);
    }

    /// What `:defined` matches: every element but a custom one that is still
    /// waiting for its definition.
    pub fn is_defined(&self, key: NodeKey) -> bool {
        self.element(key).is_some_and(|element| {
            let name: &str = &element.name.local;
            !name.contains('-') || self.defined.contains_key(name)
        })
    }

    /// Say that an element is in a state that no attribute shows, or no
    /// longer is.
    pub fn mark(&mut self, key: NodeKey, mark: Mark, on: bool) {
        self.marks.retain(|marked| *marked != (key, mark));
        if on {
            self.marks.push((key, mark));
        }
        self.changed();
    }

    /// Something changed that a selector may ask about.
    #[inline]
    fn changed(&mut self) {
        self.version += 1;
        self.matched = self.version;
    }

    /// An attribute changed. Scripts write to `style` and to `data-*` all the
    /// time, so for those what changed is kept.
    fn attribute_changed(&mut self, key: NodeKey, name: &LocalName) {
        self.version += 1;
        if &**name != "style" && !name.starts_with("data-") && !name.starts_with("aria-") {
            self.matched = self.version;
            return;
        }
        if self.quiet.len() == MAX_QUIET
            && let Some((version, ..)) = self.quiet.pop_front()
        {
            // What is forgotten could have been about anything.
            self.matched = self.matched.max(version);
        }
        self.quiet.push_back((self.version, key, name.clone()));
    }

    /// The changes since `version`, when all were of attributes that few
    /// selectors ask about.
    pub(crate) fn quiet_since(
        &self,
        version: u64,
    ) -> Option<impl Iterator<Item = (NodeKey, &LocalName)>> {
        (self.matched <= version).then(|| {
            let new = self.quiet.iter().rev();
            new.take_while(move |(at, ..)| *at > version)
                .map(|(_, key, name)| (*key, name))
        })
    }

    /// Whether an element is in that state.
    pub fn is_marked(&self, key: NodeKey, mark: Mark) -> bool {
        self.marks.contains(&(key, mark))
    }

    /// Whether the element, or one inside it, has the focus.
    pub fn has_focus_within(&self, key: NodeKey) -> bool {
        self.marks.iter().any(|(focused, mark)| {
            *mark == Mark::Focus
                && std::iter::successors(Some(*focused), |at| self.parent(*at)).any(|at| at == key)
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
        self.changed();
        self.nodes.insert(Node::new(kind, data))
    }

    pub fn create_element(&mut self, name: QualName) -> NodeKey {
        let styles = is_style(&name);
        let data = self.elements.insert(ElementData {
            name,
            attrs: Vec::new(),
        });
        let key = self.allocate(NodeKind::Element, data.index);
        if styles {
            self.styles.push(key);
        }
        key
    }

    /// Note that what a `style` or a `link` says has changed, if that is
    /// what the element is.
    #[inline]
    fn restyle(&mut self, key: NodeKey) {
        if !self.styles.is_empty() && self.element(key).is_some_and(|it| is_style(&it.name)) {
            self.restyled += 1;
        }
    }

    /// Changes whenever the stylesheets in the document may have: one was
    /// put in, moved or taken out, or says something else.
    pub fn styles_version(&mut self) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut styles = std::mem::take(&mut self.styles);
        styles.retain(|key| self.nodes.contains(*key));
        let mut hasher = DefaultHasher::new();
        self.restyled.hash(&mut hasher);
        for key in &styles {
            let root = self.ancestors(*key).last();
            (key, root, self.parent(*key), self.prev_sibling(*key)).hash(&mut hasher);
        }
        self.styles = styles;
        hasher.finish()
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
        self.changed();
        if let Some(parent) = self.parent(key) {
            self.restyle(parent);
        }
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
            self.changed();
            if let Some(parent) = self.nodes.key_at(parent) {
                self.restyle(parent);
            }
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
        self.changed();
        self.restyle(parent);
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
        self.changed();
        self.restyle(parent);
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
            self.changed();
            self.restyle(parent);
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

    /// Note every change of an attribute from now on, or no longer.
    pub fn note_attributes(&mut self, on: bool) {
        self.noting = on;
        self.noted.clear();
    }

    /// Whether there are changes no one has taken yet.
    pub fn has_noted(&self) -> bool {
        !self.noted.is_empty()
    }

    /// The changes noted, which are then forgotten.
    pub fn take_noted(&mut self) -> Vec<AttributeChange> {
        std::mem::take(&mut self.noted)
    }

    /// The changes custom elements are to hear about, which are then
    /// forgotten.
    pub fn take_reactions(&mut self) -> Vec<AttributeChange> {
        std::mem::take(&mut self.reactions)
    }

    /// Change attributes that stand for a state no one is told of: what a
    /// field holds, and whether it is ticked.
    pub fn quietly<R>(&mut self, change: impl FnOnce(&mut Self) -> R) -> R {
        let (noted, reactions) = (self.noted.len(), self.reactions.len());
        let result = change(self);
        self.noted.truncate(noted);
        self.reactions.truncate(reactions);
        result
    }

    /// Note a change of the attribute `name`, which was `old`.
    fn note(&mut self, element: NodeKey, name: &QualName, old: Option<StrTendril>) {
        let heard = !self.defined.is_empty()
            && self
                .local_name(element)
                .and_then(|tag| self.defined.get(&**tag))
                .is_some_and(|observed| observed.iter().any(|known| **known == *name.local));
        if !self.noting && !heard {
            return;
        }
        let change = AttributeChange {
            element,
            local: name.local.to_string(),
            namespace: name.ns.to_string(),
            old: old.map(|old| old.to_string()),
        };
        if heard {
            self.reactions.push(change.clone());
        }
        if self.noting {
            self.noted.push(change);
        }
    }

    /// Set an attribute, replacing any attribute with the same name.
    pub fn set_attribute(&mut self, key: NodeKey, name: QualName, value: &str) {
        let Some(element) = self.element(key) else {
            return;
        };
        if let Some(position) = element.position_of(&name) {
            return self.set_attribute_value_at(key, position, value);
        }
        self.note(key, &name, None);
        self.attribute_changed(key, &name.local);
        let value = StrTendril::from_slice(value);
        if let Some(element) = self.element_mut(key) {
            element.attrs.push(Attribute { name, value });
        }
        self.restyle(key);
    }

    pub fn set_attribute_html(&mut self, key: NodeKey, local: &str, value: &str) {
        self.set_attribute(key, attribute_name(local), value);
    }

    /// Remove the attribute with this local name. Returns whether there was
    /// one.
    pub fn remove_attribute(&mut self, key: NodeKey, local: &str) -> bool {
        let position = self
            .attributes(key)
            .iter()
            .position(|attr| &*attr.name.local == local);
        position.is_some_and(|position| self.remove_attribute_at(key, position))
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
        // Removing keeps the others in document order, which the
        // serializer and `getAttributeNames` show.
        let gone = element.attrs.remove(position);
        self.attribute_changed(key, &gone.name.local);
        self.note(key, &gone.name, Some(gone.value));
        self.restyle(key);
        true
    }

    /// Change the value of the attribute at `position`.
    pub fn set_attribute_value_at(&mut self, key: NodeKey, position: usize, value: &str) {
        let watched = self.noting || !self.defined.is_empty();
        let Some(element) = self.element_mut(key) else {
            return;
        };
        let Some(attribute) = element.attrs.get_mut(position) else {
            return;
        };
        let old = std::mem::replace(&mut attribute.value, StrTendril::from_slice(value));
        let name = attribute.name.clone();
        self.attribute_changed(key, &name.local);
        if watched {
            self.note(key, &name, Some(old));
        }
        self.restyle(key);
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
