//! `Attr`: an element's attribute as an object, and the lookups that the
//! attribute methods of `Element` and of `NamedNodeMap` share.
//!
//! An element keeps its attributes itself; there are no attribute nodes
//! in the arena. An `Attr` is a platform object that stands for one of
//! them, the same object each time a script asks for the same attribute,
//! and keeps its last value once the attribute is gone.

use html5ever::{Attribute, LocalName, Namespace, Prefix, QualName};
use stint_dom::{Document, HTML_NAMESPACE, NodeKey};

use crate::glue::{Cx, Platform, Thrown};
use crate::platform::AttrData;
use crate::world::Interface;

// ---- The object's members ----

pub fn get_namespace_uri(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<Option<String>, Thrown> {
    let data = data(cx, this)?;
    Ok((!data.namespace.is_empty()).then_some(data.namespace))
}

pub fn get_prefix(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<Option<String>, Thrown> {
    let data = data(cx, this)?;
    Ok(data.prefix)
}

pub fn get_local_name(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    let data = data(cx, this)?;
    Ok(data.local)
}

pub fn get_name(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    let data = data(cx, this)?;
    Ok(data.qualified())
}

pub fn get_value(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    let data = data(cx, this)?;
    Ok(value_of(cx, &data))
}

pub fn set_value(cx: &mut Cx<'_, '_, '_>, this: NodeKey, value: String) -> Result<(), Thrown> {
    let data = data(cx, this)?;
    if let Some(element) = data.element
        && let Some(at) =
            cx.read(|_, document| position(document, element, &data.namespace, &data.local))
    {
        cx.change(|document| document.set_attribute_value_at(element, at, &value));
        return Ok(());
    }
    if let Some(stored) = cx.world_mut().platform_objects.attr_mut(this) {
        stored.value = value;
    }
    Ok(())
}

pub fn get_node_value(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    get_value(cx, this)
}

pub fn set_node_value(cx: &mut Cx<'_, '_, '_>, this: NodeKey, value: String) -> Result<(), Thrown> {
    set_value(cx, this, value)
}

pub fn get_text_content(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    get_value(cx, this)
}

pub fn set_text_content(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    value: String,
) -> Result<(), Thrown> {
    set_value(cx, this, value)
}

pub fn get_specified(_cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<bool, Thrown> {
    Ok(true)
}

pub fn get_owner_element(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
) -> Result<Option<NodeKey>, Thrown> {
    let data = data(cx, this)?;
    Ok(data.element)
}

// ---- What it is as a node: one alone, with no parent and no children ----

pub fn get_node_type(_cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<u16, Thrown> {
    Ok(2)
}

pub fn get_node_name(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    get_name(cx, this)
}

pub fn get_owner_document(
    cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
) -> Result<Option<NodeKey>, Thrown> {
    Ok(cx.read(|_, document| Some(document.document_node())))
}

pub fn get_is_connected(_cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<bool, Thrown> {
    Ok(false)
}

pub fn get_parent_node(
    _cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
) -> Result<Option<NodeKey>, Thrown> {
    Ok(None)
}

pub fn get_parent_element(
    _cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
) -> Result<Option<NodeKey>, Thrown> {
    Ok(None)
}

pub fn get_first_child(
    _cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
) -> Result<Option<NodeKey>, Thrown> {
    Ok(None)
}

pub fn get_last_child(_cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<Option<NodeKey>, Thrown> {
    Ok(None)
}

pub fn get_previous_sibling(
    _cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
) -> Result<Option<NodeKey>, Thrown> {
    Ok(None)
}

pub fn get_next_sibling(
    _cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
) -> Result<Option<NodeKey>, Thrown> {
    Ok(None)
}

pub fn has_child_nodes(_cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<bool, Thrown> {
    Ok(false)
}

pub fn clone_node(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    _subtree: bool,
) -> Result<Platform, Thrown> {
    let mut data = data(cx, this)?;
    data.value = value_of(cx, &data);
    data.element = None;
    let key = cx
        .world_mut()
        .platform_objects
        .insert(crate::platform::Object::Attr(data));
    Ok(Platform {
        interface: Interface::Attr,
        key,
    })
}

/// What the `Attr` at `this` stands for.
fn data(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<AttrData, Thrown> {
    cx.world()
        .platform_objects
        .attr(this)
        .cloned()
        .ok_or_else(|| cx.throw("Illegal invocation"))
}

/// Its value: the element's attribute while it has one, and what it keeps
/// after.
fn value_of(cx: &mut Cx<'_, '_, '_>, data: &AttrData) -> String {
    let Some(element) = data.element else {
        return data.value.clone();
    };
    cx.read(|_, document| {
        position(document, element, &data.namespace, &data.local)
            .and_then(|at| document.attributes(element).get(at))
            .map_or_else(
                || data.value.clone(),
                |attribute| attribute.value.to_string(),
            )
    })
}

// ---- Looking an attribute up, as the DOM Standard says ----

/// Whether the element's names are spelled in lower case: an element in
/// the HTML namespace of an HTML document.
pub(crate) fn lowercased(document: &Document, element: NodeKey) -> bool {
    document
        .namespace(element)
        .is_some_and(|ns| &**ns == HTML_NAMESPACE)
}

/// A name as the element keeps it.
pub(crate) fn spelled(document: &Document, element: NodeKey, name: &str) -> String {
    if lowercased(document, element) {
        name.to_ascii_lowercase()
    } else {
        name.to_owned()
    }
}

/// The attribute's name as scripts spell it: the prefix and the local
/// name, with a colon between.
pub(crate) fn qualified_name(attribute: &Attribute) -> String {
    match &attribute.name.prefix {
        Some(prefix) => format!("{prefix}:{}", attribute.name.local),
        None => attribute.name.local.to_string(),
    }
}

/// Whether a name may be an attribute's local name: not empty, and
/// without whitespace or the characters that would end it in markup.
pub(crate) fn valid_local_name(name: &str) -> bool {
    !name.is_empty()
        && !name
            .chars()
            .any(|c| c.is_ascii_whitespace() || c == '\0' || matches!(c, '/' | '=' | '>'))
}

/// The first attribute whose qualified name is `qualified`.
pub(crate) fn named(document: &Document, element: NodeKey, qualified: &str) -> Option<usize> {
    document
        .attributes(element)
        .iter()
        .position(|attribute| is_called(attribute, qualified))
}

/// Whether `qualified` is the attribute's [`qualified_name`], without
/// making the name.
fn is_called(attribute: &Attribute, qualified: &str) -> bool {
    let local = &*attribute.name.local;
    match &attribute.name.prefix {
        Some(prefix) => qualified
            .strip_prefix(&**prefix)
            .and_then(|rest| rest.strip_prefix(':'))
            .is_some_and(|rest| rest == local),
        None => qualified == local,
    }
}

/// The attribute with this namespace and local name.
pub(crate) fn position(
    document: &Document,
    element: NodeKey,
    namespace: &str,
    local: &str,
) -> Option<usize> {
    document
        .attributes(element)
        .iter()
        .position(|attribute| &*attribute.name.local == local && &*attribute.name.ns == namespace)
}

/// An `Attr` that stands for the element's attribute.
fn stands_for(element: NodeKey, attribute: &Attribute) -> AttrData {
    AttrData {
        element: Some(element),
        namespace: attribute.name.ns.to_string(),
        prefix: attribute
            .name
            .prefix
            .as_ref()
            .map(|prefix| prefix.to_string()),
        local: attribute.name.local.to_string(),
        value: attribute.value.to_string(),
    }
}

/// The `Attr` object of the element's attribute at `at`: the one there
/// already is for it, as a browser answers.
pub(crate) fn object_at(cx: &mut Cx<'_, '_, '_>, element: NodeKey, at: usize) -> Option<Platform> {
    let (qualified, data) = cx.read(|_, document| {
        let attribute = document.attributes(element).get(at)?;
        Some((qualified_name(attribute), stands_for(element, attribute)))
    })?;
    let key = cx
        .world_mut()
        .platform_objects
        .attribute(element, &qualified, data);
    Some(Platform {
        interface: Interface::Attr,
        key,
    })
}

/// The `Attr` of the attribute called `qualified`, spelled as the element
/// spells it.
pub(crate) fn object_named(
    cx: &mut Cx<'_, '_, '_>,
    element: NodeKey,
    qualified: &str,
) -> Option<Platform> {
    let at =
        cx.read(|_, document| named(document, element, &spelled(document, element, qualified)))?;
    object_at(cx, element, at)
}

/// The `Attr` of the attribute with this namespace and local name.
pub(crate) fn object_in(
    cx: &mut Cx<'_, '_, '_>,
    element: NodeKey,
    namespace: &str,
    local: &str,
) -> Option<Platform> {
    let at = cx.read(|_, document| position(document, element, namespace, local))?;
    object_at(cx, element, at)
}

/// Put the attribute `attr` stands for on `element`, as `setAttributeNode`
/// does: an attribute already there of that name is replaced, and the
/// `Attr` of it is what comes back.
pub(crate) fn set_on(
    cx: &mut Cx<'_, '_, '_>,
    element: NodeKey,
    attr: NodeKey,
) -> Result<Option<Platform>, Thrown> {
    let data = data(cx, attr)?;
    if let Some(other) = data.element
        && other != element
    {
        return Err(cx.error("InUseAttributeError", "The attribute is in use."));
    }
    let at = cx.read(|_, document| position(document, element, &data.namespace, &data.local));
    let old = match at {
        Some(at) => object_at(cx, element, at),
        None => None,
    };
    if old.is_some_and(|old| old.key == attr) {
        return Ok(old);
    }
    // What the attribute said until now, for the `Attr` that is leaving.
    let replaced = old.map(|old| {
        let value = cx.read(|_, document| {
            document
                .attributes(element)
                .get(at.unwrap_or(usize::MAX))
                .map_or_else(String::new, |attribute| attribute.value.to_string())
        });
        (old, value)
    });
    let value = value_of(cx, &data);
    match at {
        Some(at) => cx.change(|document| document.set_attribute_value_at(element, at, &value)),
        None => {
            let namespace = if data.namespace.is_empty() {
                stint_dom::attribute_name(&data.local)
            } else {
                QualName {
                    prefix: data.prefix.as_deref().map(Prefix::from),
                    ns: Namespace::from(data.namespace.as_str()),
                    local: LocalName::from(data.local.as_str()),
                }
            };
            cx.change(|document| document.set_attribute(element, namespace, &value));
        }
    }
    if let Some((old, value)) = replaced {
        cx.world_mut().platform_objects.detach(old.key, &value);
    }
    cx.world_mut().platform_objects.attach(attr, element);
    Ok(old)
}

/// Take the attribute at `at` off `element`, and answer the `Attr` that
/// stood for it.
pub(crate) fn remove_at(cx: &mut Cx<'_, '_, '_>, element: NodeKey, at: usize) -> Option<Platform> {
    let object = object_at(cx, element, at)?;
    let value = cx.read(|_, document| {
        document
            .attributes(element)
            .get(at)
            .map_or_else(String::new, |attribute| attribute.value.to_string())
    });
    cx.change(|document| document.remove_attribute_at(element, at));
    cx.world_mut().platform_objects.detach(object.key, &value);
    Some(object)
}

/// Remove the attribute called `qualified`, and answer the `Attr` that
/// stood for it.
pub(crate) fn remove_named(
    cx: &mut Cx<'_, '_, '_>,
    element: NodeKey,
    qualified: &str,
) -> Option<Platform> {
    let at =
        cx.read(|_, document| named(document, element, &spelled(document, element, qualified)))?;
    remove_at(cx, element, at)
}

/// Remove the attribute with this namespace and local name.
pub(crate) fn remove_in(
    cx: &mut Cx<'_, '_, '_>,
    element: NodeKey,
    namespace: &str,
    local: &str,
) -> Option<Platform> {
    let at = cx.read(|_, document| position(document, element, namespace, local))?;
    remove_at(cx, element, at)
}
