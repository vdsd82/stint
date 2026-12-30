//! `ChildNode`: what a node that can be a child answers, whoever it is.

use stint_dom::NodeKey;

use crate::glue::{Cx, Js, Thrown};
use crate::native::parent_node::{items, may_place, place, staying};

pub fn before<'s>(
    cx: &mut Cx<'_, 's, '_>,
    this: NodeKey,
    nodes: Vec<Js<'s>>,
) -> Result<(), Thrown> {
    let items = items(cx, nodes)?;
    let (parent, next) = cx.read(|_, document| {
        let next = staying(document, Some(this), &items);
        (document.parent(this), next)
    });
    parent.map_or(Ok(()), |parent| place(cx, parent, items, next))
}

pub fn after<'s>(cx: &mut Cx<'_, 's, '_>, this: NodeKey, nodes: Vec<Js<'s>>) -> Result<(), Thrown> {
    let items = items(cx, nodes)?;
    let (parent, next) = cx.read(|_, document| {
        let next = staying(document, document.next_sibling(this), &items);
        (document.parent(this), next)
    });
    parent.map_or(Ok(()), |parent| place(cx, parent, items, next))
}

pub fn replace_with<'s>(
    cx: &mut Cx<'_, 's, '_>,
    this: NodeKey,
    nodes: Vec<Js<'s>>,
) -> Result<(), Thrown> {
    let items = items(cx, nodes)?;
    let (parent, next) = cx.read(|_, document| {
        let next = staying(document, document.next_sibling(this), &items);
        (document.parent(this), next)
    });
    let Some(parent) = parent else {
        return Ok(());
    };
    may_place(cx, parent, &items)?;
    cx.change(|document| document.remove(this));
    place(cx, parent, items, next)
}

pub fn remove(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<(), Thrown> {
    cx.change(|document| document.remove(this));
    Ok(())
}
