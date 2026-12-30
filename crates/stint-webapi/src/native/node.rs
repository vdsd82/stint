//! `Node`: the tree every kind of node shares.

use stint_dom::{Document, NodeKey, NodeKind};
use v8::PinScope;

use crate::glue::{Cx, Js, Platform, Thrown};
use crate::interop;
use crate::world::{Collection, Interface};

pub fn get_node_type(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<u16, Thrown> {
    Ok(cx.read(|_, document| u16::from(document.kind(this).map_or(0, NodeKind::node_type))))
}

pub fn get_node_name(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    Ok(cx.read(|_, document| node_name_of(document, this)))
}

pub fn get_base_uri(cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<String, Thrown> {
    Ok(cx.world().base().to_owned())
}

pub fn get_is_connected(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<bool, Thrown> {
    Ok(cx.world().is_connected(this))
}

pub fn get_owner_document(
    cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
) -> Result<Option<NodeKey>, Thrown> {
    Ok(cx.read(|_, document| Some(document.document_node())))
}

pub fn get_root_node(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    _options: Js<'_>,
) -> Result<NodeKey, Thrown> {
    Ok(cx.read(|_, document| document.ancestors(this).last().unwrap_or(this)))
}

pub fn get_parent_node(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<Option<NodeKey>, Thrown> {
    Ok(cx.read(|_, document| document.parent(this)))
}

pub fn get_parent_element(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
) -> Result<Option<NodeKey>, Thrown> {
    Ok(cx.read(|_, document| {
        document
            .parent(this)
            .filter(|parent| document.is_element(*parent))
    }))
}

pub fn get_child_nodes(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<Platform, Thrown> {
    Ok(Platform {
        interface: Interface::NodeList,
        key: kept(cx, Collection::ChildNodes(this)),
    })
}

pub fn get_first_child(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<Option<NodeKey>, Thrown> {
    Ok(cx.read(|_, document| document.first_child(this)))
}

pub fn get_last_child(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<Option<NodeKey>, Thrown> {
    Ok(cx.read(|_, document| document.last_child(this)))
}

pub fn get_previous_sibling(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
) -> Result<Option<NodeKey>, Thrown> {
    Ok(cx.read(|_, document| document.prev_sibling(this)))
}

pub fn get_next_sibling(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<Option<NodeKey>, Thrown> {
    Ok(cx.read(|_, document| document.next_sibling(this)))
}

pub fn get_node_value(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<Option<String>, Thrown> {
    Ok(cx.read(|_, document| {
        is_character_data(document, this)
            .then(|| document.data(this).unwrap_or_default().to_owned())
    }))
}

pub fn set_node_value(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    value: Option<String>,
) -> Result<(), Thrown> {
    // `null` is the empty string, as it is for `data`.
    let value = value.unwrap_or_default();
    cx.change(|document| {
        if is_character_data(document, this) {
            document.set_data(this, &value);
        }
    });
    Ok(())
}

pub fn get_text_content(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<Option<String>, Thrown> {
    Ok(cx.read(|_, document| {
        (document.kind(this) != Some(NodeKind::Document)).then(|| document.text_content(this))
    }))
}

pub fn set_text_content(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    value: Option<String>,
) -> Result<(), Thrown> {
    let value = value.unwrap_or_default();
    cx.change(|document| {
        if document.kind(this) != Some(NodeKind::Document) {
            document.set_text_content(this, &value);
        }
    });
    Ok(())
}

pub fn has_child_nodes(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<bool, Thrown> {
    Ok(cx.read(|_, document| document.first_child(this).is_some()))
}

pub fn normalize(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<(), Thrown> {
    cx.change(|document| normalize_node(document, this));
    Ok(())
}

pub fn clone_node(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    subtree: bool,
) -> Result<NodeKey, Thrown> {
    let copy = cx.change(|document| {
        if subtree {
            document.clone_subtree(this)
        } else {
            shallow_copy(document, this)
        }
    });
    copy.ok_or_else(|| cx.throw("Illegal invocation"))
}

pub fn is_equal_node(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    other: Option<NodeKey>,
) -> Result<bool, Thrown> {
    Ok(other.is_some_and(|other| cx.read(|_, document| equal_nodes(document, this, other))))
}

pub fn is_same_node(
    _cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    other: Option<NodeKey>,
) -> Result<bool, Thrown> {
    Ok(other == Some(this))
}

pub fn compare_document_position(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    other: NodeKey,
) -> Result<u16, Thrown> {
    let position = cx.read(|_, document| compare(document, this, other));
    Ok(position as u16)
}

pub fn contains(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    other: Option<NodeKey>,
) -> Result<bool, Thrown> {
    let Some(other) = other else {
        return Ok(false);
    };
    Ok(cx.read(|_, document| {
        document.contains(other) && (other == this || document.contains_node(this, other))
    }))
}

pub fn lookup_prefix(
    _cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
    _namespace: Option<String>,
) -> Result<Option<String>, Thrown> {
    Ok(None)
}

pub fn lookup_namespace_uri(
    _cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
    _prefix: Option<String>,
) -> Result<Option<String>, Thrown> {
    Ok(None)
}

pub fn is_default_namespace(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    namespace: Option<String>,
) -> Result<bool, Thrown> {
    let namespace = namespace.unwrap_or_default();
    Ok(cx.read(|_, document| {
        document
            .namespace(this)
            .is_none_or(|mine| **mine == namespace)
    }))
}

pub fn insert_before(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    node: NodeKey,
    child: Option<NodeKey>,
) -> Result<NodeKey, Thrown> {
    if child != Some(node) {
        insert(cx.scope_mut(), this, node, child)?;
    }
    Ok(node)
}

pub fn append_child(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    node: NodeKey,
) -> Result<NodeKey, Thrown> {
    insert(cx.scope_mut(), this, node, None)?;
    Ok(node)
}

pub fn replace_child(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    node: NodeKey,
    child: NodeKey,
) -> Result<NodeKey, Thrown> {
    // Whatever is wrong is found before anything moves.
    may_insert(cx.scope(), this, node, Some(child))?;
    let before = cx.change(|document| {
        // The node that moves in cannot mark its own place.
        let before = match document.next_sibling(child) {
            Some(next) if next == node => document.next_sibling(node),
            next => next,
        };
        document.remove(child);
        before
    });
    insert(cx.scope_mut(), this, node, before)?;
    Ok(child)
}

pub fn remove_child(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    child: NodeKey,
) -> Result<NodeKey, Thrown> {
    let removed = cx.world_mut().with_document_mut(|document| {
        document.parent(child) == Some(this) && {
            document.remove(child);
            true
        }
    });
    if !removed {
        return Err(cx.error("NotFoundError", NOT_A_CHILD));
    }
    Ok(child)
}

const NOT_A_CHILD: &str = "the node is not a child of this one";

/// The object of the `[SameObject]` collection `what` describes.
fn kept(cx: &Cx<'_, '_, '_>, what: Collection) -> NodeKey {
    cx.world_mut()
        .platform_objects
        .collection(crate::platform::Object::NodeList(what))
}

/// Whether the node is one whose data `nodeValue` is.
fn is_character_data(document: &Document, key: NodeKey) -> bool {
    document
        .kind(key)
        .is_some_and(|kind| kind.is_character_data())
}

/// The name `nodeName` reports.
pub fn node_name_of(document: &Document, key: NodeKey) -> String {
    match document.kind(key) {
        Some(NodeKind::Element) => {
            let name = document.local_name(key).map_or("", |name| &**name);
            if document.is_html_element(key, name) {
                name.to_uppercase()
            } else {
                name.to_owned()
            }
        }
        Some(NodeKind::DocumentType) => document
            .doctype(key)
            .map_or_else(String::new, |doctype| doctype.name.to_string()),
        Some(NodeKind::ProcessingInstruction) => document
            .instruction(key)
            .map_or_else(String::new, |instruction| instruction.target.to_string()),
        Some(kind) => kind.default_node_name().to_owned(),
        None => String::new(),
    }
}

/// The name of the error it is for `parent` to take `child` before
/// `before`, if it is one. The DOM's rules, minus the ones about where a
/// document may hold what.
fn refusal(
    document: &Document,
    parent: NodeKey,
    child: NodeKey,
    before: Option<NodeKey>,
) -> Option<&'static str> {
    let holds = matches!(
        document.kind(parent),
        Some(NodeKind::Document | NodeKind::Fragment | NodeKind::Element)
    );
    let held = !matches!(
        document.kind(child),
        None | Some(NodeKind::Document | NodeKind::DocumentType)
    );
    if !holds || parent == child || document.would_cycle(child, parent) {
        return Some("HierarchyRequestError");
    }
    if before.is_some_and(|before| document.parent(before) != Some(parent)) {
        return Some("NotFoundError");
    }
    (!held).then_some("HierarchyRequestError")
}

/// Throw what the DOM does if `child` cannot go under `parent`, before
/// `before`. To be asked before the world is borrowed to change: making
/// the error reads the world.
pub(crate) fn may_insert(
    scope: &PinScope<'_, '_>,
    parent: NodeKey,
    child: NodeKey,
    before: Option<NodeKey>,
) -> Result<(), Thrown> {
    let refused =
        interop::world(scope).with_document(|document| refusal(document, parent, child, before));
    match refused {
        None => Ok(()),
        Some(name) => {
            let why = if name == "NotFoundError" {
                NOT_A_CHILD
            } else {
                "the node cannot go there"
            };
            Err(crate::dom_exception::throw(scope, name, why))
        }
    }
}

/// Put `child` under `parent`, before `before`, as the DOM would: a
/// document fragment lends its children, and the scripts that land in the
/// document run: an inline one at once, any other when its code is there.
pub(crate) fn insert(
    scope: &mut PinScope<'_, '_>,
    parent: NodeKey,
    child: NodeKey,
    before: Option<NodeKey>,
) -> Result<(), Thrown> {
    may_insert(scope, parent, child, before)?;
    let mut world = interop::world_mut(scope);
    let (mut landed, mut scripts, mut links) = (Vec::new(), Vec::new(), Vec::new());
    world.with_document_mut(|document| {
        if document.kind(child) == Some(NodeKind::Fragment) {
            for grandchild in document.children(child).collect::<Vec<_>>() {
                document.insert_before(parent, grandchild, before);
                landed.push(grandchild);
            }
        } else {
            document.insert_before(parent, child, before);
            landed.push(child);
        }
        if document.is_connected(parent) {
            for key in landed
                .iter()
                .flat_map(|root| std::iter::once(*root).chain(document.subtree(*root)))
            {
                if document.is_html_element(key, "script") {
                    scripts.push(key);
                } else if document.is_html_element(key, "link") {
                    links.push(key);
                }
            }
        }
    });
    for script in &scripts {
        world.queue_script(*script);
    }
    drop(world);
    for script in scripts {
        crate::hooks::run_inserted(scope, script);
    }
    for link in links {
        crate::hooks::linked(scope, link);
    }
    Ok(())
}

/// A copy of one node, without its children, in its document.
pub(crate) fn shallow_copy(document: &mut Document, key: NodeKey) -> Option<NodeKey> {
    if document.kind(key) == Some(NodeKind::Element) {
        let data = document.element(key)?;
        let name = data.name.clone();
        let attrs = data.attrs.clone();
        let copy = document.create_element(name);
        document.element_mut(copy)?.attrs = attrs;
        return Some(copy);
    }
    document.clone_subtree(key)
}

/// Merge adjacent text nodes and drop the empty ones, below `root`.
fn normalize_node(document: &mut Document, root: NodeKey) {
    let mut parents = vec![root];
    while let Some(parent) = parents.pop() {
        merge_texts(document, parent, &mut parents);
    }
}

/// Do so among the children of `parent`, and list its elements.
fn merge_texts(document: &mut Document, parent: NodeKey, elements: &mut Vec<NodeKey>) {
    let children: Vec<NodeKey> = document.children(parent).collect();
    let mut previous_text: Option<NodeKey> = None;
    for child in children {
        if document.kind(child) == Some(NodeKind::Text) {
            if let Some(previous) = previous_text {
                let merged = format!(
                    "{}{}",
                    document.data(previous).unwrap_or_default(),
                    document.data(child).unwrap_or_default()
                );
                document.remove(child);
                document.set_data(previous, &merged);
                continue;
            }
            if document.data(child).is_some_and(str::is_empty) {
                document.remove(child);
                continue;
            }
            previous_text = Some(child);
        } else {
            previous_text = None;
            if document.is_element(child) {
                elements.push(child);
            }
        }
    }
}

/// Whether two nodes are alike, as `isEqualNode` means it: the same kind,
/// name, attributes and children, in order.
fn equal_nodes(document: &Document, a: NodeKey, b: NodeKey) -> bool {
    let mut pairs = vec![(a, b)];
    while let Some((a, b)) = pairs.pop() {
        if !alike(document, a, b, &mut pairs) {
            return false;
        }
    }
    true
}

/// Whether two nodes are alike themselves. Their children are added to
/// `pairs`, to be compared next.
fn alike(document: &Document, a: NodeKey, b: NodeKey, pairs: &mut Vec<(NodeKey, NodeKey)>) -> bool {
    use NodeKind::*;
    if a == b {
        return true;
    }
    match (document.kind(a), document.kind(b)) {
        (Some(Element), Some(Element)) => {
            let same_name = document.local_name(a) == document.local_name(b)
                && document.namespace(a) == document.namespace(b);
            let mine = document.attributes(a);
            let theirs = document.attributes(b);
            let same_attributes = mine.len() == theirs.len()
                && mine.iter().all(|attribute| {
                    theirs.iter().any(|other| {
                        other.value == attribute.value
                            && other.name.local == attribute.name.local
                            && other.name.ns == attribute.name.ns
                    })
                });
            same_name && same_attributes && equal_children(document, a, b, pairs)
        }
        (Some(Text), Some(Text)) | (Some(Comment), Some(Comment)) => {
            document.data(a) == document.data(b)
        }
        (Some(DocumentType), Some(DocumentType)) => document
            .doctype(a)
            .zip(document.doctype(b))
            .is_some_and(|(mine, theirs)| {
                mine.name == theirs.name
                    && mine.public_id == theirs.public_id
                    && mine.system_id == theirs.system_id
            }),
        (Some(ProcessingInstruction), Some(ProcessingInstruction)) => document
            .instruction(a)
            .zip(document.instruction(b))
            .is_some_and(|(mine, theirs)| mine.target == theirs.target && mine.data == theirs.data),
        (Some(Document), Some(Document)) | (Some(Fragment), Some(Fragment)) => {
            equal_children(document, a, b, pairs)
        }
        _ => false,
    }
}

/// Whether two nodes have as many children, which are added to `pairs`.
fn equal_children(
    document: &Document,
    a: NodeKey,
    b: NodeKey,
    pairs: &mut Vec<(NodeKey, NodeKey)>,
) -> bool {
    let (mut mine, mut theirs) = (document.children(a), document.children(b));
    loop {
        match (mine.next(), theirs.next()) {
            (Some(mine), Some(theirs)) => pairs.push((mine, theirs)),
            (None, None) => return true,
            _ => return false,
        }
    }
}

/// `compareDocumentPosition`, after the DOM's algorithm: `node1` is the
/// argument, `node2` the receiver, and the result says where `node1` stands.
pub fn compare(document: &Document, this: NodeKey, other: NodeKey) -> u32 {
    const DISCONNECTED: u32 = 1;
    const PRECEDING: u32 = 2;
    const FOLLOWING: u32 = 4;
    const CONTAINS: u32 = 8;
    const CONTAINED_BY: u32 = 16;
    const SPECIFIC: u32 = 32;
    if this == other {
        return 0;
    }
    let root_of = |key| document.ancestors(key).last().unwrap_or(key);
    if root_of(this) != root_of(other) {
        // Out of the DOM's hands: the older node comes first.
        let order = if other.index < this.index {
            PRECEDING
        } else {
            FOLLOWING
        };
        return DISCONNECTED | SPECIFIC | order;
    }
    if document.contains_node(other, this) {
        return CONTAINS | PRECEDING;
    }
    if document.contains_node(this, other) {
        return CONTAINED_BY | FOLLOWING;
    }
    // Neither holds the other: compare where their nearest shared parent
    // puts the branches they hang from.
    let mut branch = this;
    let mut other_branch = other;
    while let (Some(up), Some(other_up)) = (document.parent(branch), document.parent(other_branch))
    {
        if up == other_up {
            break;
        }
        branch = up;
        other_branch = other_up;
    }
    let Some(shared) = document.parent(branch) else {
        return DISCONNECTED | SPECIFIC | FOLLOWING;
    };
    let order: Vec<NodeKey> = document.children(shared).collect();
    let at = order.iter().position(|key| *key == branch);
    let other_at = order.iter().position(|key| *key == other_branch);
    match (at, other_at) {
        (Some(at), Some(other_at)) if at < other_at => FOLLOWING,
        (Some(_), Some(_)) => PRECEDING,
        _ => DISCONNECTED | SPECIFIC | FOLLOWING,
    }
}

/// Fire a bubbling, cancelable event of `kind` on the node for the
/// script, the way `click()` and its kind do.
pub(crate) fn fire_on(
    scope: &mut PinScope<'_, '_>,
    target: NodeKey,
    kind: &str,
    interface: Interface,
) -> Result<(), Thrown> {
    crate::events::synthesize(scope, target, interface, kind, true, true)
}
