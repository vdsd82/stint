//! CSS selector matching over a [`Document`], on the `selectors` crate's
//! engine (the one Servo and Lightning CSS use).
//!
//! ```ignore
//! let list = SelectorList::parse("div.card > a[href]")?;
//! let links = list.select_all(&document, document.document_node());
//! ```

use std::fmt;
use std::ops::Deref;

use cssparser::ToCss;
use html5ever::tree_builder::QuirksMode as DocumentQuirks;
use html5ever::{LocalName, Namespace};
use precomputed_hash::PrecomputedHash;
use selectors::OpaqueElement;
use selectors::attr::{AttrSelectorOperation, CaseSensitivity, NamespaceConstraint};
use selectors::context::{
    MatchingContext, MatchingForInvalidation, MatchingMode, NeedsSelectorFlags,
    QuirksMode as SelectorQuirks, SelectorCaches,
};
use selectors::matching::ElementSelectorFlags;
use selectors::parser::{
    Combinator, Component, ParseRelative, SelectorImpl, SelectorParseErrorKind,
};

use crate::arena::NodeKey;
use crate::document::{Document, Mark};

/// A selector that does not parse.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SelectorError {
    selector: String,
    reason: String,
}

impl SelectorError {
    fn new(selector: &str, reason: impl Into<String>) -> Self {
        Self {
            selector: selector.trim().to_owned(),
            reason: reason.into(),
        }
    }
}

impl fmt::Display for SelectorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid selector `{}`: {}", self.selector, self.reason)
    }
}

impl std::error::Error for SelectorError {}

/// A parse failure in terms a caller can show.
fn describe(kind: cssparser::ParseErrorKind<SelectorParseErrorKind>) -> String {
    match kind {
        cssparser::ParseErrorKind::Custom(custom) => format!("{custom:?}"),
        other => format!("{other:?}"),
    }
}

/// Whether every `[`, `(` and quote in `selector` is closed. The engine
/// recovers from some unclosed input by assuming a close at the end, where a
/// browser throws.
fn balanced(selector: &str) -> bool {
    let (mut brackets, mut parens, mut quote) = (0usize, 0usize, None);
    let mut escaped = false;
    for unit in selector.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        match (unit, quote) {
            ('\\', None) => escaped = true,
            (opened @ ('\'' | '"'), None) => quote = Some(opened),
            (closed, Some(opened)) if closed == opened => quote = None,
            ('[', None) => brackets += 1,
            (']', None) => brackets = brackets.saturating_sub(1),
            ('(', None) => parens += 1,
            (')', None) => parens = parens.saturating_sub(1),
            _ => {}
        }
    }
    brackets == 0 && parens == 0 && quote.is_none() && !escaped
}

/// A parsed selector list. Parse once, match against any number of nodes.
#[derive(Clone, Debug)]
pub struct SelectorList {
    selectors: selectors::SelectorList<Impl>,
    source: String,
}

impl SelectorList {
    pub fn parse(selector: &str) -> Result<Self, SelectorError> {
        if !balanced(selector) {
            return Err(SelectorError::new(
                selector,
                "unbalanced brackets or quotes",
            ));
        }
        let mut parser = cssparser::Parser::new(selector);
        let selectors =
            selectors::SelectorList::parse(&SelectorParser, &mut parser, ParseRelative::No)
                .map_err(|error| SelectorError::new(selector, describe(error.kind)))?;
        if !parser.is_exhausted() {
            return Err(SelectorError::new(selector, "unexpected trailing text"));
        }
        let source = selector.trim().to_owned();
        if source.is_empty() {
            return Err(SelectorError::new(selector, "selector is empty"));
        }
        Ok(Self { selectors, source })
    }

    /// The text this list was parsed from, trimmed.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// The first element at or below `root` that matches, in tree order.
    pub fn select_first(&self, document: &Document, root: NodeKey) -> Option<NodeKey> {
        let mut caches = SelectorCaches::default();
        let mut context = MatchingContext::new(
            MatchingMode::Normal,
            None,
            &mut caches,
            selector_quirks(document),
            NeedsSelectorFlags::No,
            MatchingForInvalidation::No,
        );
        context.scope_element = scope(document, root);
        candidates(document, root)
            .find(|node| document.is_element(*node) && self.matches(document, *node, &mut context))
    }

    /// Every element at or below `root` that matches, in tree order.
    pub fn select_all(&self, document: &Document, root: NodeKey) -> Vec<NodeKey> {
        let mut caches = SelectorCaches::default();
        let mut context = MatchingContext::new(
            MatchingMode::Normal,
            None,
            &mut caches,
            selector_quirks(document),
            NeedsSelectorFlags::No,
            MatchingForInvalidation::No,
        );
        context.scope_element = scope(document, root);
        candidates(document, root)
            .filter(|node| {
                document.is_element(*node) && self.matches(document, *node, &mut context)
            })
            .collect()
    }

    /// Highest specificity in this list.
    pub fn specificity(&self) -> u32 {
        self.selectors
            .slice()
            .iter()
            .map(|s| s.specificity())
            .max()
            .unwrap_or_default()
    }

    /// What an element must have for a list of one selector to match it, in
    /// lower case, as quirks mode takes ids and classes in either case.
    /// What elements around one must have for it to match, as far as that is
    /// told by an id, a class or a tag.
    pub(crate) fn around(&self) -> Vec<RuleKey> {
        let [selector] = self.selectors.slice() else {
            return Vec::new();
        };
        let mut keys = Vec::new();
        let mut around = false;
        for component in selector.iter_raw_match_order() {
            match component {
                Component::Combinator(Combinator::Descendant | Combinator::Child) => around = true,
                Component::Combinator(_) => around = false,
                Component::ID(id) if around => {
                    keys.push(RuleKey::Id(id.0.to_ascii_lowercase().to_string()));
                }
                Component::Class(class) if around => {
                    keys.push(RuleKey::Class(class.0.to_ascii_lowercase().to_string()));
                }
                Component::LocalName(tag) if around => {
                    keys.push(RuleKey::Tag(tag.name.0.to_ascii_lowercase().to_string()));
                }
                _ => {}
            }
        }
        keys
    }

    pub(crate) fn key(&self) -> RuleKey {
        let [selector] = self.selectors.slice() else {
            return RuleKey::Any;
        };
        let mut key = RuleKey::Any;
        for component in selector.iter() {
            match component {
                Component::ID(id) => return RuleKey::Id(id.0.to_ascii_lowercase().to_string()),
                Component::Class(class) => {
                    key = RuleKey::Class(class.0.to_ascii_lowercase().to_string())
                }
                Component::LocalName(tag) if key == RuleKey::Any => {
                    key = RuleKey::Tag(tag.name.0.to_ascii_lowercase().to_string());
                }
                _ => {}
            }
        }
        key
    }

    /// Whether one element matches this list.
    pub fn matches_element(&self, document: &Document, node: NodeKey) -> bool {
        let mut caches = SelectorCaches::default();
        let mut context = MatchingContext::new(
            MatchingMode::Normal,
            None,
            &mut caches,
            selector_quirks(document),
            NeedsSelectorFlags::No,
            MatchingForInvalidation::No,
        );
        document.is_element(node) && self.matches(document, node, &mut context)
    }

    /// The same, where `:scope` is the element a script asked on.
    pub fn matches_in(&self, document: &Document, node: NodeKey, asked: NodeKey) -> bool {
        let mut caches = SelectorCaches::default();
        let mut context = MatchingContext::new(
            MatchingMode::Normal,
            None,
            &mut caches,
            selector_quirks(document),
            NeedsSelectorFlags::No,
            MatchingForInvalidation::No,
        );
        context.scope_element = scope(document, asked);
        document.is_element(node) && self.matches(document, node, &mut context)
    }

    fn matches(
        &self,
        document: &Document,
        node: NodeKey,
        context: &mut MatchingContext<Impl>,
    ) -> bool {
        let element = Elem {
            document,
            key: node,
        };
        selectors::matching::matches_selector_list(&self.selectors, element, context)
    }
}

/// See [`SelectorList::key`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum RuleKey {
    Id(String),
    Class(String),
    Tag(String),
    Any,
}

/// `root` itself, then everything below it in tree order.
fn candidates(document: &Document, root: NodeKey) -> impl Iterator<Item = NodeKey> + '_ {
    std::iter::once(root).chain(document.subtree(root))
}

/// What `:scope` stands for: the element asked, or for a document the root
/// element, which is what no scope means.
fn scope(document: &Document, key: NodeKey) -> Option<OpaqueElement> {
    let element = Elem { document, key };
    document
        .is_element(key)
        .then(|| selectors::Element::opaque(&element))
}

fn selector_quirks(document: &Document) -> SelectorQuirks {
    match document.quirks_mode() {
        DocumentQuirks::Quirks => SelectorQuirks::Quirks,
        DocumentQuirks::LimitedQuirks | DocumentQuirks::NoQuirks => SelectorQuirks::NoQuirks,
    }
}

/// One element under inspection.
#[derive(Clone, Copy)]
struct Elem<'d> {
    document: &'d Document,
    key: NodeKey,
}

impl Elem<'_> {
    fn at(&self, key: NodeKey) -> Self {
        Self {
            document: self.document,
            key,
        }
    }
}

impl Deref for Elem<'_> {
    type Target = NodeKey;

    fn deref(&self) -> &NodeKey {
        &self.key
    }
}

impl fmt::Debug for Elem<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Elem({:?})", self.key)
    }
}

impl PartialEq for Elem<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

/// HTML elements that can be disabled, required or checked.
const FORM_CONTROLS: &[&str] = &[
    "button", "input", "select", "textarea", "optgroup", "option", "fieldset",
];

impl selectors::Element for Elem<'_> {
    type Impl = Impl;

    fn opaque(&self) -> OpaqueElement {
        // The arena slot's address is stable while matching, because matching
        // never mutates the document.
        self.document
            .node(self.key)
            .map_or_else(|| OpaqueElement::new(&self.key), OpaqueElement::new)
    }

    fn parent_element(&self) -> Option<Self> {
        let parent = self.document.parent(self.key)?;
        self.document.is_element(parent).then(|| self.at(parent))
    }

    fn parent_node_is_shadow_root(&self) -> bool {
        false
    }

    fn containing_shadow_host(&self) -> Option<Self> {
        None
    }

    fn is_pseudo_element(&self) -> bool {
        false
    }

    fn prev_sibling_element(&self) -> Option<Self> {
        let mut sibling = self.document.prev_sibling(self.key)?;
        while !self.document.is_element(sibling) {
            sibling = self.document.prev_sibling(sibling)?;
        }
        Some(self.at(sibling))
    }

    fn next_sibling_element(&self) -> Option<Self> {
        let mut sibling = self.document.next_sibling(self.key)?;
        while !self.document.is_element(sibling) {
            sibling = self.document.next_sibling(sibling)?;
        }
        Some(self.at(sibling))
    }

    fn first_element_child(&self) -> Option<Self> {
        let child = self.document.child_elements(self.key).next()?;
        Some(self.at(child))
    }

    fn is_html_element_in_html_document(&self) -> bool {
        self.document
            .namespace(self.key)
            .is_some_and(|namespace| &**namespace == crate::document::HTML_NAMESPACE)
    }

    fn has_local_name(&self, local_name: &LocalName) -> bool {
        self.document.local_name(self.key) == Some(local_name)
    }

    fn has_namespace(&self, namespace: &Namespace) -> bool {
        self.document.namespace(self.key) == Some(namespace)
    }

    fn is_same_type(&self, other: &Self) -> bool {
        self.document.local_name(self.key) == other.document.local_name(other.key)
            && self.document.namespace(self.key) == other.document.namespace(other.key)
    }

    fn attr_matches(
        &self,
        namespace: &NamespaceConstraint<&NamespaceUrl>,
        local_name: &Local,
        operation: &AttrSelectorOperation<&AttrValue>,
    ) -> bool {
        let Some(element) = self.document.element(self.key) else {
            return false;
        };
        let Some(attr) = element.attrs.iter().find(|attr| match namespace {
            NamespaceConstraint::Any => attr.name.local == local_name.0,
            NamespaceConstraint::Specific(url) => {
                attr.name.local == local_name.0 && attr.name.ns == url.0
            }
        }) else {
            return false;
        };
        match operation {
            AttrSelectorOperation::Exists => true,
            AttrSelectorOperation::WithValue {
                operator,
                case_sensitivity,
                value,
            } => operator.eval_str(&attr.value, &value.0, *case_sensitivity),
        }
    }

    fn match_non_ts_pseudo_class(
        &self,
        pseudo_class: &NonTSPseudoClass,
        _context: &mut MatchingContext<Impl>,
    ) -> bool {
        let document = self.document;
        let key = self.key;
        let control = FORM_CONTROLS
            .iter()
            .any(|name| document.is_html_element(key, name));
        let has = |name: &str| document.has_attribute(key, name);
        match pseudo_class {
            // Never hovered, active or visited, with no fragment to target
            // and no full screen.
            NonTSPseudoClass::Hover
            | NonTSPseudoClass::Active
            | NonTSPseudoClass::Visited
            | NonTSPseudoClass::Target
            | NonTSPseudoClass::Fullscreen => false,
            NonTSPseudoClass::Focus | NonTSPseudoClass::FocusVisible => {
                document.is_marked(key, Mark::Focus)
            }
            NonTSPseudoClass::FocusWithin => document.has_focus_within(key),
            NonTSPseudoClass::PopoverOpen => document.is_marked(key, Mark::Popover),
            NonTSPseudoClass::Modal => document.is_marked(key, Mark::Modal),
            NonTSPseudoClass::Defined => document.is_defined(key),
            NonTSPseudoClass::Link | NonTSPseudoClass::AnyLink => self.is_link(),
            NonTSPseudoClass::Checked => {
                document.is_html_element(key, "option") && has("selected")
                    || matches!(document.attribute(key, "type"), Some("checkbox" | "radio"))
                        && has("checked")
            }
            NonTSPseudoClass::Disabled => control && has("disabled"),
            NonTSPseudoClass::Enabled => control && !has("disabled"),
            NonTSPseudoClass::Required => control && has("required"),
            NonTSPseudoClass::Optional => control && !has("required"),
            NonTSPseudoClass::ReadOnly => has("readonly") || !control,
            NonTSPseudoClass::ReadWrite => control && !has("readonly") && !has("disabled"),
        }
    }

    fn match_pseudo_element(
        &self,
        _pseudo_element: &Pseudo,
        _context: &mut MatchingContext<Impl>,
    ) -> bool {
        // A pseudo-element is never an element of the document.
        false
    }

    fn apply_selector_flags(&self, _flags: ElementSelectorFlags) {}

    fn is_link(&self) -> bool {
        let document = self.document;
        (document.is_html_element(self.key, "a") || document.is_html_element(self.key, "area"))
            && document.has_attribute(self.key, "href")
    }

    fn is_html_slot_element(&self) -> bool {
        self.document.is_html_element(self.key, "slot")
    }

    fn has_id(&self, id: &Ident, case_sensitivity: CaseSensitivity) -> bool {
        self.document
            .attribute(self.key, "id")
            .is_some_and(|actual| case_sensitivity.eq(actual.as_bytes(), id.0.as_bytes()))
    }

    fn has_class(&self, name: &Ident, case_sensitivity: CaseSensitivity) -> bool {
        self.document
            .classes(self.key)
            .any(|class| case_sensitivity.eq(class.as_bytes(), name.0.as_bytes()))
    }

    fn has_custom_state(&self, _name: &Ident) -> bool {
        false
    }

    fn imported_part(&self, _name: &Ident) -> Option<Ident> {
        None
    }

    fn is_part(&self, _name: &Ident) -> bool {
        false
    }

    fn is_empty(&self) -> bool {
        self.document
            .children(self.key)
            .all(|child| !self.document.is_element(child) && !self.document.is_text(child))
    }

    fn is_root(&self) -> bool {
        self.document.parent(self.key) == Some(self.document.document_node())
    }

    fn add_element_unique_hashes(&self, _filter: &mut selectors::bloom::BloomFilter) -> bool {
        false
    }
}

// ---------------------------------------------------------------------------
// The engine's types, wired to the atoms html5ever hands us.
//
// Every type needs `ToCss`, which the atom types do not implement, so each
// is a newtype that writes its name back out.

#[derive(Clone, Debug, Default)]
pub struct Impl;

/// An identifier: tag names, class names, ids.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Ident(pub LocalName);

/// A tag name, borrowing to html5ever's `LocalName` when matched.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Local(pub LocalName);

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct NamespaceUrl(pub Namespace);

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct NamespacePrefix(pub html5ever::Prefix);

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct AttrValue(pub String);

impl From<&str> for Ident {
    fn from(value: &str) -> Self {
        Self(LocalName::from(value))
    }
}

impl From<&str> for Local {
    fn from(value: &str) -> Self {
        Self(LocalName::from(value))
    }
}

impl From<&str> for NamespaceUrl {
    fn from(value: &str) -> Self {
        Self(Namespace::from(value))
    }
}

impl From<&str> for NamespacePrefix {
    fn from(value: &str) -> Self {
        Self(html5ever::Prefix::from(value))
    }
}

impl From<&str> for AttrValue {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl std::borrow::Borrow<LocalName> for Local {
    fn borrow(&self) -> &LocalName {
        &self.0
    }
}

impl std::borrow::Borrow<Namespace> for NamespaceUrl {
    fn borrow(&self) -> &Namespace {
        &self.0
    }
}

impl PrecomputedHash for Ident {
    fn precomputed_hash(&self) -> u32 {
        self.0.precomputed_hash()
    }
}

impl PrecomputedHash for Local {
    fn precomputed_hash(&self) -> u32 {
        self.0.precomputed_hash()
    }
}

impl PrecomputedHash for NamespaceUrl {
    fn precomputed_hash(&self) -> u32 {
        self.0.precomputed_hash()
    }
}

impl ToCss for Ident {
    fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
        cssparser::serialize_identifier(&self.0, dest)
    }
}

impl ToCss for Local {
    fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
        cssparser::serialize_identifier(&self.0, dest)
    }
}

impl ToCss for NamespaceUrl {
    fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
        cssparser::serialize_string(&self.0, dest)
    }
}

impl ToCss for NamespacePrefix {
    fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
        cssparser::serialize_identifier(&self.0, dest)
    }
}

impl ToCss for AttrValue {
    fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
        cssparser::serialize_string(&self.0, dest)
    }
}

/// The simple pseudo-classes this engine can evaluate without layout or
/// interaction state.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NonTSPseudoClass {
    Hover,
    Active,
    Focus,
    Checked,
    Disabled,
    Enabled,
    Required,
    Optional,
    ReadOnly,
    ReadWrite,
    Link,
    AnyLink,
    Visited,
    Defined,
    Target,
    FocusVisible,
    FocusWithin,
    PopoverOpen,
    Modal,
    Fullscreen,
}

impl NonTSPseudoClass {
    const ALL: &[(&str, Self)] = &[
        ("hover", Self::Hover),
        ("active", Self::Active),
        ("focus", Self::Focus),
        ("checked", Self::Checked),
        ("disabled", Self::Disabled),
        ("enabled", Self::Enabled),
        ("required", Self::Required),
        ("optional", Self::Optional),
        ("read-only", Self::ReadOnly),
        ("read-write", Self::ReadWrite),
        ("link", Self::Link),
        ("any-link", Self::AnyLink),
        ("visited", Self::Visited),
        ("defined", Self::Defined),
        ("target", Self::Target),
        ("focus-visible", Self::FocusVisible),
        ("focus-within", Self::FocusWithin),
        ("popover-open", Self::PopoverOpen),
        ("modal", Self::Modal),
        ("fullscreen", Self::Fullscreen),
    ];

    fn name(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(_, variant)| *variant == self)
            .map_or("", |(name, _)| name)
    }
}

impl selectors::parser::NonTSPseudoClass for NonTSPseudoClass {
    fn is_active_or_hover(&self) -> bool {
        matches!(self, Self::Hover | Self::Active)
    }

    fn is_user_action_state(&self) -> bool {
        matches!(self, Self::Hover | Self::Active | Self::Focus)
    }
}

impl ToCss for NonTSPseudoClass {
    fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
        dest.write_str(":")?;
        dest.write_str(self.name())
    }
}

/// A pseudo-element. It parses, so that `::before` is a valid selector, but
/// it never matches an element of the document.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Pseudo {
    name: String,
}

impl From<&str> for Pseudo {
    fn from(name: &str) -> Self {
        Self {
            name: name.to_owned(),
        }
    }
}

impl selectors::parser::PseudoElement for Pseudo {}

impl ToCss for Pseudo {
    fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
        dest.write_str("::")?;
        cssparser::serialize_identifier(&self.name, dest)
    }
}

impl SelectorImpl for Impl {
    type ExtraMatchingData<'a> = ();
    type AttrValue = AttrValue;
    type Identifier = Ident;
    type LocalName = Local;
    type NamespaceUrl = NamespaceUrl;
    type NamespacePrefix = NamespacePrefix;
    type BorrowedNamespaceUrl = Namespace;
    type BorrowedLocalName = LocalName;
    type NonTSPseudoClass = NonTSPseudoClass;
    type PseudoElement = Pseudo;
}

/// Pseudo-elements browsers accept in `querySelector`, all of which match
/// nothing there.
const PSEUDO_ELEMENTS: &[&str] = &[
    "before",
    "after",
    "first-line",
    "first-letter",
    "selection",
    "marker",
    "placeholder",
    "file-selector-button",
    "backdrop",
    "details-content",
    "scroll-button",
    "scroll-marker",
    "scroll-marker-group",
    "view-transition",
];

/// The error the selector parser raises for something it does not know.
fn unsupported<E>() -> cssparser::ParseError<E>
where
    E: From<SelectorParseErrorKind>,
{
    cssparser::ParseError {
        kind: cssparser::ParseErrorKind::Custom(
            SelectorParseErrorKind::UnsupportedPseudoClassOrElement.into(),
        ),
    }
}

#[derive(Clone, Debug, Default)]
struct SelectorParser;

impl<'i> selectors::parser::Parser<'i> for SelectorParser {
    type Impl = Impl;
    type Error = SelectorParseErrorKind;

    fn parse_is_and_where(&self) -> bool {
        true
    }

    fn parse_has(&self) -> bool {
        true
    }

    fn parse_nth_child_of(&self) -> bool {
        true
    }

    fn parse_parent_selector(&self) -> bool {
        true
    }

    fn parse_non_ts_pseudo_class(
        &self,
        name: &str,
    ) -> Result<NonTSPseudoClass, cssparser::ParseError<Self::Error>> {
        NonTSPseudoClass::ALL
            .iter()
            .find(|(known, _)| *known == name)
            .map(|(_, variant)| *variant)
            .ok_or_else(unsupported)
    }

    fn parse_pseudo_element(
        &self,
        name: &str,
    ) -> Result<Pseudo, cssparser::ParseError<Self::Error>> {
        if PSEUDO_ELEMENTS.contains(&name) {
            Ok(Pseudo::from(name))
        } else {
            Err(unsupported())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builder::parse_html;

    fn document() -> Document {
        parse_html(
            br#"<!doctype html><html><head><title>t</title></head><body id="b" class="page dark">
            <div class="card" data-x="a b"><a class="link" href="/x">One</a><a href="/y" target="_blank">Two</a></div>
            <div class="card selected"><input type="checkbox" checked disabled><input required></div>
            <p></p><ul><li>1</li><li class="last">2</li></ul></body></html>"#,
        )
        .document
    }

    fn tags(document: &Document, nodes: &[NodeKey]) -> Vec<String> {
        nodes
            .iter()
            .map(|node| document.local_name(*node).unwrap().to_string())
            .collect()
    }

    #[test]
    fn matches_by_tag_class_id_and_combinator() {
        let document = document();
        let root = document.document_node();
        assert_eq!(
            tags(
                &document,
                &SelectorList::parse("a.link")
                    .unwrap()
                    .select_all(&document, root)
            ),
            ["a"]
        );
        assert_eq!(
            tags(
                &document,
                &SelectorList::parse("div.card > a")
                    .unwrap()
                    .select_all(&document, root)
            ),
            ["a", "a"]
        );
        assert_eq!(
            tags(
                &document,
                &SelectorList::parse("#b a[href^='/x']")
                    .unwrap()
                    .select_all(&document, root)
            ),
            ["a"]
        );
        assert_eq!(
            tags(
                &document,
                &SelectorList::parse("body.page.dark p + ul li.last")
                    .unwrap()
                    .select_all(&document, root)
            ),
            ["li"]
        );
        assert!(
            SelectorList::parse("div ~ p")
                .unwrap()
                .select_first(&document, root)
                .is_some()
        );
    }

    #[test]
    fn matches_structural_and_logical_pseudo_classes() {
        let document = document();
        let root = document.document_node();
        let all = |selector: &str| {
            SelectorList::parse(selector)
                .unwrap()
                .select_all(&document, root)
                .len()
        };
        assert_eq!(all(":root"), 1);
        assert_eq!(all("p:empty"), 1);
        assert_eq!(all("li:last-child"), 1);
        assert_eq!(all("li:nth-child(2)"), 1);
        assert_eq!(all(":is(ul, ol) :is(li)"), 2);
        assert_eq!(all("div:has(> input[checked])"), 1);
        assert_eq!(all("a:not([target])"), 1);
        assert_eq!(all(":link"), 2);
    }

    #[test]
    fn matches_form_state_pseudo_classes() {
        let document = document();
        let root = document.document_node();
        let all = |selector: &str| {
            SelectorList::parse(selector)
                .unwrap()
                .select_all(&document, root)
                .len()
        };
        assert_eq!(all("input:checked"), 1);
        assert_eq!(all("input:disabled"), 1);
        assert_eq!(all("input:enabled"), 1);
        assert_eq!(all("input:required"), 1);
        assert_eq!(all("input:optional"), 1);
        assert_eq!(all("input:hover"), 0);
        assert_eq!(all("input::placeholder"), 0);
    }

    #[test]
    fn matches_subtree_root_itself() {
        let document = document();
        let list = SelectorList::parse("ul").unwrap();
        let ul = list
            .select_first(&document, document.document_node())
            .unwrap();
        assert_eq!(list.select_all(&document, ul), [ul]);
        assert!(list.matches_element(&document, ul));
        assert!(!list.matches_element(&document, document.document_node()));
    }

    #[test]
    fn attribute_operators() {
        let document = document();
        let root = document.document_node();
        let all = |selector: &str| {
            SelectorList::parse(selector)
                .unwrap()
                .select_all(&document, root)
                .len()
        };
        assert_eq!(all("[data-x~='b']"), 1);
        assert_eq!(all("[data-x*=' ']"), 1);
        assert_eq!(all("a[target='_BLANK' i]"), 1);
        assert_eq!(all("a[target='_blank']"), 1);
        assert_eq!(all("[data-x='a b']"), 1);
        assert_eq!(all("[lang]"), 0);
    }

    #[test]
    fn finds_attributes_set_after_parsing() {
        let mut document = document();
        let root = document.document_node();
        let key = SelectorList::parse("ul")
            .unwrap()
            .select_first(&document, root)
            .unwrap();
        document.set_attribute_html(key, "clip-path", "url(#a)");
        for selector in ["[clip-path]", "ul[clip-path=\"url(#a)\"]"] {
            let list = SelectorList::parse(selector).unwrap();
            assert_eq!(list.select_all(&document, root), [key], "{selector}");
        }
    }

    #[test]
    fn rejects_invalid_selectors() {
        for bad in [
            "",
            "   ",
            "div >",
            "::unknown-pseudo",
            ":not-a-pseudo",
            "[unclosed",
        ] {
            assert!(SelectorList::parse(bad).is_err(), "should reject {bad:?}");
        }
    }

    #[test]
    fn case_sensitivity_follows_quirks_mode() {
        // In quirks mode, class and id selectors are matched ASCII
        // case-insensitively, as in browsers.
        let quirks = parse_html(b"<div class='Card'></div>").document;
        let no_quirks = parse_html(b"<!doctype html><div class='Card'></div>").document;
        let count = |document: &Document, selector: &str| {
            SelectorList::parse(selector)
                .unwrap()
                .select_all(document, document.document_node())
                .len()
        };
        assert_eq!(count(&quirks, ".card"), 1);
        assert_eq!(count(&quirks, ".CARD"), 1);
        assert_eq!(count(&no_quirks, ".card"), 0);
        assert_eq!(count(&no_quirks, ".Card"), 1);
    }
}
