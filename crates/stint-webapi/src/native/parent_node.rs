//! `ParentNode`: what a node that holds elements answers, whoever it is.

use stint_dom::{Document, NodeKey};

use crate::glue::{Cx, Js, NodeOrString, Platform, Thrown};
use crate::native::node::{insert, may_insert};
use crate::native::node_list::{fresh, same};
use crate::world::{Collection, Interface};

pub fn get_children(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<Platform, Thrown> {
    same(cx, Interface::HtmlCollection, Collection::Children(this))
}

pub fn get_first_element_child(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
) -> Result<Option<NodeKey>, Thrown> {
    Ok(cx.read(|_, document| document.child_elements(this).next()))
}

pub fn get_last_element_child(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
) -> Result<Option<NodeKey>, Thrown> {
    // The last child that is an element, past any text after it.
    Ok(cx.read(|_, document| {
        std::iter::successors(document.last_child(this), |node| {
            document.prev_sibling(*node)
        })
        .find(|node| document.is_element(*node))
    }))
}

pub fn get_child_element_count(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<u32, Thrown> {
    let count = cx.read(|_, document| document.child_elements(this).count());
    Ok(u32::try_from(count).unwrap_or(u32::MAX))
}

pub fn prepend<'s>(
    cx: &mut Cx<'_, 's, '_>,
    this: NodeKey,
    nodes: Vec<Js<'s>>,
) -> Result<(), Thrown> {
    let items = items(cx, nodes)?;
    let first = cx.read(|_, document| staying(document, document.first_child(this), &items));
    place(cx, this, items, first)
}

pub fn append<'s>(
    cx: &mut Cx<'_, 's, '_>,
    this: NodeKey,
    nodes: Vec<Js<'s>>,
) -> Result<(), Thrown> {
    let items = items(cx, nodes)?;
    place(cx, this, items, None)
}

pub fn replace_children<'s>(
    cx: &mut Cx<'_, 's, '_>,
    this: NodeKey,
    nodes: Vec<Js<'s>>,
) -> Result<(), Thrown> {
    let items = items(cx, nodes)?;
    may_place(cx, this, &items)?;
    cx.change(|document| document.clear_children(this));
    place(cx, this, items, None)
}

pub fn query_selector(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    selectors: String,
) -> Result<Option<NodeKey>, Thrown> {
    let list = selectors_of(cx, &selectors)?;
    // The selector may match `this` too, but only what is below it counts.
    Ok(
        cx.read(|_, document| match list.select_first(document, this) {
            Some(first) if first == this => list.select_all(document, this).get(1).copied(),
            first => first,
        }),
    )
}

pub fn query_selector_all(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    selectors: String,
) -> Result<Platform, Thrown> {
    let list = selectors_of(cx, &selectors)?;
    let mut found = cx.read(|_, document| list.select_all(document, this));
    found.retain(|node| *node != this);
    fresh(cx, Interface::NodeList, Collection::Fixed(found.into()))
}

/// A selector list, or the `SyntaxError` a browser throws.
pub(crate) fn selectors_of(
    cx: &Cx<'_, '_, '_>,
    source: &str,
) -> Result<stint_dom::SelectorList, Thrown> {
    stint_dom::SelectorList::parse(source).map_err(|error| cx.syntax_error(error.to_string()))
}

/// What a `(Node or DOMString)...` argument came to.
pub(crate) fn items<'s>(
    cx: &mut Cx<'_, 's, '_>,
    nodes: Vec<Js<'s>>,
) -> Result<Vec<NodeOrString>, Thrown> {
    nodes
        .into_iter()
        .map(|value| crate::glue::node_or_string(cx, value.0))
        .collect()
}

/// The first node from `start` on, among its siblings, that is not itself
/// one of `items`. A node about to move cannot mark where the others go.
pub(crate) fn staying(
    document: &Document,
    start: Option<NodeKey>,
    items: &[NodeOrString],
) -> Option<NodeKey> {
    std::iter::successors(start, |node| document.next_sibling(*node)).find(|node| {
        !items
            .iter()
            .any(|item| matches!(item, NodeOrString::Node(moved) if moved == node))
    })
}

/// Throw if one of them cannot go under `parent`: to be asked before what
/// they replace is taken out.
pub(crate) fn may_place(
    cx: &Cx<'_, '_, '_>,
    parent: NodeKey,
    items: &[NodeOrString],
) -> Result<(), Thrown> {
    items.iter().try_for_each(|item| match item {
        NodeOrString::Node(node) => may_insert(cx.scope(), parent, *node, None),
        NodeOrString::Text(_) => Ok(()),
    })
}

/// Put them under `parent` before `before`, in order. Text becomes a text
/// node; a fragment lends its children; a script that lands in the
/// document is queued to run.
pub(crate) fn place(
    cx: &mut Cx<'_, '_, '_>,
    parent: NodeKey,
    items: Vec<NodeOrString>,
    before: Option<NodeKey>,
) -> Result<(), Thrown> {
    for item in items {
        match item {
            NodeOrString::Node(node) => insert(cx.scope_mut(), parent, node, before)?,
            NodeOrString::Text(text) => {
                let created = cx.change(|document| document.create_text_node(&text));
                insert(cx.scope_mut(), parent, created, before)?;
            }
        }
    }
    Ok(())
}
