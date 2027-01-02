//! `Element`: the DOM Standard's, with what the HTML Standard adds to
//! the element interface itself.

use html5ever::{LocalName, Namespace, Prefix, QualName};
use stint_dom::{NodeKey, import_subtree};

use crate::glue::{Cx, Js, Platform, Thrown};
use crate::native::attr;
use crate::native::dimensions;
use crate::native::dom_rect_list;
use crate::native::node;
use crate::native::node_list::fresh;
use crate::native::parent_node::selectors_of;
use crate::platform::{AttrData, Object as Kept, Rect};
use crate::world::{Collection, Interface};

pub use super::child_node::{after, before, remove, replace_with};
pub use super::html_element::{get_dataset, get_style};
pub use super::inner_html::{get_inner_html, set_inner_html};
pub use super::non_document_type_child_node::{
    get_next_element_sibling, get_previous_element_sibling,
};
pub use super::parent_node::{
    append, get_child_element_count, get_children, get_first_element_child, get_last_element_child,
    prepend, query_selector, query_selector_all, replace_children,
};

const XML_NAMESPACE: &str = "http://www.w3.org/XML/1998/namespace";
const XMLNS_NAMESPACE: &str = "http://www.w3.org/2000/xmlns/";

// ---- What it is ----

pub fn get_namespace_uri(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<Option<String>, Thrown> {
    Ok(cx.read(|_, document| document.namespace(this).map(|ns| ns.to_string())))
}

pub fn get_prefix(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<Option<String>, Thrown> {
    Ok(cx.read(|_, document| {
        document
            .element(this)
            .and_then(|element| element.name.prefix.as_ref())
            .map(|prefix| prefix.to_string())
    }))
}

pub fn get_local_name(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    Ok(cx.read(|_, document| {
        document
            .local_name(this)
            .map_or_else(String::new, |name| name.to_string())
    }))
}

pub fn get_tag_name(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    Ok(cx.read(|_, document| node::node_name_of(document, this)))
}

// ---- The attributes a property stands for ----

pub fn get_id(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    attribute(cx, this, "id")
}

pub fn set_id(cx: &mut Cx<'_, '_, '_>, this: NodeKey, value: String) -> Result<(), Thrown> {
    cx.change(|document| document.set_attribute_html(this, "id", &value));
    Ok(())
}

pub fn get_class_name(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    attribute(cx, this, "class")
}

pub fn set_class_name(cx: &mut Cx<'_, '_, '_>, this: NodeKey, value: String) -> Result<(), Thrown> {
    cx.change(|document| document.set_attribute_html(this, "class", &value));
    Ok(())
}

pub fn get_class_list(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<Platform, Thrown> {
    Ok(Platform {
        interface: Interface::DomTokenList,
        key: cx
            .world_mut()
            .platform_objects
            .facet(Interface::DomTokenList, this),
    })
}

pub fn get_attributes(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<Platform, Thrown> {
    Ok(Platform {
        interface: Interface::NamedNodeMap,
        key: cx
            .world_mut()
            .platform_objects
            .facet(Interface::NamedNodeMap, this),
    })
}

fn attribute_or_none(cx: &mut Cx<'_, '_, '_>, this: NodeKey, name: &str) -> Option<String> {
    cx.read(|_, document| document.attribute(this, name).map(str::to_owned))
}

/// Write an attribute, or take it away.
fn set_attribute_or_none(cx: &mut Cx<'_, '_, '_>, this: NodeKey, name: &str, value: Option<&str>) {
    match value {
        Some(value) => cx.change(|document| document.set_attribute_html(this, name, value)),
        None => {
            cx.change(|document| document.remove_attribute(this, name));
        }
    }
}

macro_rules! nullable {
    ($($get:ident, $set:ident, $name:literal;)*) => {
        $(
            #[doc = concat!("The `", $name, "` attribute, or `null` with none.")]
            pub fn $get(
                cx: &mut Cx<'_, '_, '_>,
                this: NodeKey,
            ) -> Result<Option<String>, Thrown> {
                Ok(attribute_or_none(cx, this, $name))
            }

            #[doc = concat!("Write the `", $name, "` attribute; `null` takes it away.")]
            pub fn $set(
                cx: &mut Cx<'_, '_, '_>,
                this: NodeKey,
                value: Option<String>,
            ) -> Result<(), Thrown> {
                set_attribute_or_none(cx, this, $name, value.as_deref());
                Ok(())
            }
        )*
    };
}

nullable! {
    get_slot, set_slot, "slot";
    get_aria_atomic, set_aria_atomic, "aria-atomic";
    get_aria_auto_complete, set_aria_auto_complete, "aria-autocomplete";
    get_aria_busy, set_aria_busy, "aria-busy";
    get_aria_checked, set_aria_checked, "aria-checked";
    get_aria_col_count, set_aria_col_count, "aria-colcount";
    get_aria_col_index, set_aria_col_index, "aria-colindex";
    get_aria_col_span, set_aria_col_span, "aria-colspan";
    get_aria_current, set_aria_current, "aria-current";
    get_aria_description, set_aria_description, "aria-description";
    get_aria_disabled, set_aria_disabled, "aria-disabled";
    get_aria_expanded, set_aria_expanded, "aria-expanded";
    get_aria_has_popup, set_aria_has_popup, "aria-haspopup";
    get_aria_hidden, set_aria_hidden, "aria-hidden";
    get_aria_invalid, set_aria_invalid, "aria-invalid";
    get_aria_key_shortcuts, set_aria_key_shortcuts, "aria-keyshortcuts";
    get_aria_label, set_aria_label, "aria-label";
    get_aria_level, set_aria_level, "aria-level";
    get_aria_live, set_aria_live, "aria-live";
    get_aria_modal, set_aria_modal, "aria-modal";
    get_aria_multi_line, set_aria_multi_line, "aria-multiline";
    get_aria_multi_selectable, set_aria_multi_selectable, "aria-multiselectable";
    get_aria_orientation, set_aria_orientation, "aria-orientation";
    get_aria_placeholder, set_aria_placeholder, "aria-placeholder";
    get_aria_pos_in_set, set_aria_pos_in_set, "aria-posinset";
    get_aria_pressed, set_aria_pressed, "aria-pressed";
    get_aria_read_only, set_aria_read_only, "aria-readonly";
    get_aria_required, set_aria_required, "aria-required";
    get_aria_role_description, set_aria_role_description, "aria-roledescription";
    get_aria_row_count, set_aria_row_count, "aria-rowcount";
    get_aria_row_index, set_aria_row_index, "aria-rowindex";
    get_aria_row_span, set_aria_row_span, "aria-rowspan";
    get_aria_selected, set_aria_selected, "aria-selected";
    get_aria_set_size, set_aria_set_size, "aria-setsize";
    get_aria_sort, set_aria_sort, "aria-sort";
    get_aria_value_max, set_aria_value_max, "aria-valuemax";
    get_aria_value_min, set_aria_value_min, "aria-valuemin";
    get_aria_value_now, set_aria_value_now, "aria-valuenow";
    get_aria_value_text, set_aria_value_text, "aria-valuetext";
}

/// The value of the attribute, or the empty string.
fn attribute(cx: &mut Cx<'_, '_, '_>, this: NodeKey, local: &str) -> Result<String, Thrown> {
    Ok(cx.read(|_, document| {
        document
            .attribute(this, local)
            .unwrap_or_default()
            .to_owned()
    }))
}

// ---- Attributes by name ----

pub fn has_attributes(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<bool, Thrown> {
    Ok(cx.read(|_, document| !document.attributes(this).is_empty()))
}

pub fn get_attribute_names(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<Vec<String>, Thrown> {
    Ok(cx.read(|_, document| {
        document
            .attributes(this)
            .iter()
            .map(attr::qualified_name)
            .collect()
    }))
}

pub fn get_attribute(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    qualified_name: String,
) -> Result<Option<String>, Thrown> {
    Ok(cx.read(|_, document| {
        let at = attr::named(
            document,
            this,
            &attr::spelled(document, this, &qualified_name),
        )?;
        Some(document.attributes(this).get(at)?.value.to_string())
    }))
}

pub fn get_attribute_ns(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    namespace: Option<String>,
    local_name: String,
) -> Result<Option<String>, Thrown> {
    Ok(cx.read(|_, document| {
        let at = attr::position(
            document,
            this,
            namespace.as_deref().unwrap_or_default(),
            &local_name,
        )?;
        Some(document.attributes(this).get(at)?.value.to_string())
    }))
}

pub fn has_attribute(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    qualified_name: String,
) -> Result<bool, Thrown> {
    Ok(cx.read(|_, document| {
        attr::named(
            document,
            this,
            &attr::spelled(document, this, &qualified_name),
        )
        .is_some()
    }))
}

pub fn has_attribute_ns(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    namespace: Option<String>,
    local_name: String,
) -> Result<bool, Thrown> {
    Ok(cx.read(|_, document| {
        attr::position(
            document,
            this,
            namespace.as_deref().unwrap_or_default(),
            &local_name,
        )
        .is_some()
    }))
}

pub fn set_attribute(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    qualified_name: String,
    value: String,
) -> Result<(), Thrown> {
    if !attr::valid_local_name(&qualified_name) {
        return Err(cx.error(
            "InvalidCharacterError",
            format!(
                "Failed to execute 'setAttribute' on 'Element': '{qualified_name}' is not a valid attribute name."
            ),
        ));
    }
    let (name, at) = cx.read(|_, document| {
        let name = attr::spelled(document, this, &qualified_name);
        let at = attr::named(document, this, &name);
        (name, at)
    });
    cx.change(|document| match at {
        Some(at) => document.set_attribute_value_at(this, at, &value),
        None => document.set_attribute_html(this, &name, &value),
    });
    Ok(())
}

pub fn set_attribute_ns(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    namespace: Option<String>,
    qualified_name: String,
    value: String,
) -> Result<(), Thrown> {
    let namespace = namespace.unwrap_or_default();
    let (prefix, local) = split(&qualified_name);
    let refusal = |cx: &mut Cx<'_, '_, '_>, name: &str, what: &str| {
        cx.error(
            name,
            format!("Failed to execute 'setAttributeNS' on 'Element': {what}"),
        )
    };
    if prefix.is_some_and(|prefix| !attr::valid_local_name(prefix))
        || !attr::valid_local_name(local)
    {
        return Err(refusal(
            cx,
            "InvalidCharacterError",
            &format!("'{qualified_name}' is not a valid attribute name."),
        ));
    }
    let namespace_error = |cx: &mut Cx<'_, '_, '_>| {
        refusal(
            cx,
            "NamespaceError",
            &format!("'{qualified_name}' does not go with the namespace given."),
        )
    };
    if prefix.is_some_and(|_| namespace.is_empty())
        || (prefix == Some("xml") && namespace != XML_NAMESPACE)
        || ((qualified_name == "xmlns" || prefix == Some("xmlns")) && namespace != XMLNS_NAMESPACE)
        || (namespace == XMLNS_NAMESPACE && qualified_name != "xmlns" && prefix != Some("xmlns"))
    {
        return Err(namespace_error(cx));
    }
    let name = QualName {
        prefix: prefix.map(Prefix::from),
        ns: Namespace::from(namespace.as_str()),
        local: LocalName::from(local),
    };
    cx.change(|document| document.set_attribute(this, name, &value));
    Ok(())
}

/// A qualified name in two: its prefix, if it has one, and its local name.
fn split(qualified_name: &str) -> (Option<&str>, &str) {
    match qualified_name.split_once(':') {
        Some((prefix, local)) => (Some(prefix), local),
        None => (None, qualified_name),
    }
}

pub fn remove_attribute(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    qualified_name: String,
) -> Result<(), Thrown> {
    attr::remove_named(cx, this, &qualified_name);
    Ok(())
}

pub fn remove_attribute_ns(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    namespace: Option<String>,
    local_name: String,
) -> Result<(), Thrown> {
    attr::remove_in(
        cx,
        this,
        namespace.as_deref().unwrap_or_default(),
        &local_name,
    );
    Ok(())
}

pub fn toggle_attribute(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    qualified_name: String,
    force: Option<bool>,
) -> Result<bool, Thrown> {
    if !attr::valid_local_name(&qualified_name) {
        return Err(cx.error(
            "InvalidCharacterError",
            format!(
                "Failed to execute 'toggleAttribute' on 'Element': '{qualified_name}' is not a valid attribute name."
            ),
        ));
    }
    let name = cx.read(|_, document| attr::spelled(document, this, &qualified_name));
    let at = cx.read(|_, document| attr::named(document, this, &name));
    match at {
        None if force.unwrap_or(true) => {
            cx.change(|document| document.set_attribute_html(this, &name, ""));
            Ok(true)
        }
        None => Ok(false),
        Some(_) if force.unwrap_or(false) => Ok(true),
        Some(at) => {
            attr::remove_at(cx, this, at);
            Ok(false)
        }
    }
}

// ---- Attributes as objects ----

pub fn get_attribute_node(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    qualified_name: String,
) -> Result<Option<Platform>, Thrown> {
    Ok(attr::object_named(cx, this, &qualified_name))
}

pub fn get_attribute_node_ns(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    namespace: Option<String>,
    local_name: String,
) -> Result<Option<Platform>, Thrown> {
    Ok(attr::object_in(
        cx,
        this,
        namespace.as_deref().unwrap_or_default(),
        &local_name,
    ))
}

pub fn set_attribute_node(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    attr: Platform,
) -> Result<Option<Platform>, Thrown> {
    attr::set_on(cx, this, attr.key)
}

pub fn set_attribute_node_ns(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    attr: Platform,
) -> Result<Option<Platform>, Thrown> {
    set_attribute_node(cx, this, attr)
}

pub fn remove_attribute_node(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    attr: Platform,
) -> Result<Platform, Thrown> {
    let data = cx
        .world()
        .platform_objects
        .attr(attr.key)
        .cloned()
        .ok_or_else(|| cx.throw("Illegal invocation"));
    let data = data?;
    let held = cx.read(|_, document| attr::position(document, this, &data.namespace, &data.local));
    let object = match held {
        Some(at) => attr::object_at(cx, this, at),
        None => None,
    };
    if object.is_some_and(|object| object.key == attr.key)
        && let Some(at) = held
    {
        return attr::remove_at(cx, this, at).ok_or_else(|| missing(cx));
    }
    Err(missing(cx))
}

/// The exception for an attribute that is not on the element.
fn missing(cx: &mut Cx<'_, '_, '_>) -> Thrown {
    cx.error(
        "NotFoundError",
        "Failed to execute 'removeAttributeNode' on 'Element': The node provided is not an attribute of this element.",
    )
}

/// An `Attr` not on any element, as `document.createAttribute` makes one.
pub(crate) fn detached(cx: &mut Cx<'_, '_, '_>, data: AttrData) -> Platform {
    Platform {
        interface: Interface::Attr,
        key: cx.world_mut().platform_objects.insert(Kept::Attr(data)),
    }
}

// ---- Finding below it ----

pub fn get_elements_by_tag_name(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    qualified_name: String,
) -> Result<Platform, Thrown> {
    let tag = cx.read(|_, document| attr::spelled(document, this, &qualified_name));
    fresh(cx, Interface::NodeList, Collection::Tag { root: this, tag })
}

pub fn get_elements_by_tag_name_ns(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    namespace: Option<String>,
    qualified_name: String,
) -> Result<Platform, Thrown> {
    fresh(
        cx,
        Interface::NodeList,
        Collection::TagNs {
            root: this,
            namespace: namespace.unwrap_or_default(),
            local: qualified_name,
        },
    )
}

pub fn get_elements_by_class_name(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    class_names: String,
) -> Result<Platform, Thrown> {
    fresh(
        cx,
        Interface::HtmlCollection,
        Collection::Class {
            root: this,
            class: class_names,
        },
    )
}

pub fn closest(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    selectors: String,
) -> Result<Option<NodeKey>, Thrown> {
    let list = selectors_of(cx, &selectors)?;
    Ok(cx.read(|_, document| {
        std::iter::once(this)
            .chain(document.ancestors(this))
            .find(|node| document.is_element(*node) && list.matches_in(document, *node, this))
    }))
}

pub fn matches(cx: &mut Cx<'_, '_, '_>, this: NodeKey, selectors: String) -> Result<bool, Thrown> {
    let list = selectors_of(cx, &selectors)?;
    Ok(cx.read(|_, document| list.matches_in(document, this, this)))
}

// ---- Putting things next to it ----

pub fn insert_adjacent_html(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    where_to: String,
    html: String,
) -> Result<Option<String>, Thrown> {
    let Some((parent, before)) = adjacent(cx, this, &where_to, "insertAdjacentHTML")? else {
        return Ok(None);
    };
    // A script that comes this way is not run, as a browser does not run
    // it.
    let parsed = super::inner_html::fragment(cx, parent, &html);
    let children = super::inner_html::fragment_children(&parsed);
    let mut copies = Vec::new();
    cx.change(|document| {
        for child in &children {
            if let Some(copy) = import_subtree(document, &parsed, *child) {
                document.insert_before(parent, copy, before);
                copies.push(copy);
            }
        }
    });
    super::inner_html::silence(cx, &copies);
    Ok(None)
}

pub fn insert_adjacent_element(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    where_to: String,
    element: NodeKey,
) -> Result<Option<NodeKey>, Thrown> {
    let Some((parent, before)) = adjacent(cx, this, &where_to, "insertAdjacentElement")? else {
        return Ok(None);
    };
    node::insert(cx.scope_mut(), parent, element, before)?;
    Ok(Some(element))
}

pub fn insert_adjacent_text(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    where_to: String,
    text: String,
) -> Result<(), Thrown> {
    let Some((parent, before)) = adjacent(cx, this, &where_to, "insertAdjacentText")? else {
        return Ok(());
    };
    let created = cx.change(|document| document.create_text_node(&text));
    node::insert(cx.scope_mut(), parent, created, before)
}

/// Where `insertAdjacent*` puts things: the parent, and the child it goes
/// before. `None` when the element has no parent to put it beside.
fn adjacent(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    where_to: &str,
    operation: &str,
) -> Result<Option<(NodeKey, Option<NodeKey>)>, Thrown> {
    let (parent, before, known) =
        cx.read(|_, document| match where_to.to_ascii_lowercase().as_str() {
            "beforebegin" => (document.parent(this), Some(this), true),
            "afterbegin" => (Some(this), document.first_child(this), true),
            "beforeend" => (Some(this), None, true),
            "afterend" => (document.parent(this), document.next_sibling(this), true),
            _ => (None, None, false),
        });
    if !known {
        return Err(cx.syntax_error(format!(
            "Failed to execute '{operation}' on 'Element': The value provided ('{where_to}') is not one of 'beforebegin', 'afterbegin', 'beforeend', or 'afterend'."
        )));
    }
    Ok(parent.map(|parent| (parent, before)))
}

// ---- Markup as a whole ----

pub fn get_outer_html(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    Ok(cx.read(|_, document| stint_dom::to_html(document, Some(this))))
}

pub fn set_outer_html(cx: &mut Cx<'_, '_, '_>, this: NodeKey, html: String) -> Result<(), Thrown> {
    let (parent, before) =
        cx.read(|_, document| (document.parent(this), document.next_sibling(this)));
    let Some(parent) = parent else {
        return Ok(());
    };
    let parsed = super::inner_html::fragment(cx, parent, &html);
    let children = super::inner_html::fragment_children(&parsed);
    let mut copies = Vec::new();
    cx.change(|document| {
        document.remove(this);
        for child in &children {
            if let Some(copy) = import_subtree(document, &parsed, *child) {
                document.insert_before(parent, copy, before);
                copies.push(copy);
            }
        }
    });
    super::inner_html::silence(cx, &copies);
    Ok(())
}

// ---- Scrolling and layout ----
//
// There is no layout, so nothing has a position and nothing scrolls.

pub fn scroll_1(_cx: &mut Cx<'_, '_, '_>, _this: NodeKey, _options: Js<'_>) -> Result<(), Thrown> {
    Ok(())
}

pub fn scroll_2(_cx: &mut Cx<'_, '_, '_>, _this: NodeKey, _x: f64, _y: f64) -> Result<(), Thrown> {
    Ok(())
}

pub fn scroll_to_1(
    _cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
    _options: Js<'_>,
) -> Result<(), Thrown> {
    Ok(())
}

pub fn scroll_to_2(
    _cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
    _x: f64,
    _y: f64,
) -> Result<(), Thrown> {
    Ok(())
}

pub fn scroll_by_1(
    _cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
    _options: Js<'_>,
) -> Result<(), Thrown> {
    Ok(())
}

pub fn scroll_by_2(
    _cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
    _x: f64,
    _y: f64,
) -> Result<(), Thrown> {
    Ok(())
}

pub fn get_scroll_top(_cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<f64, Thrown> {
    Ok(0.0)
}

pub fn set_scroll_top(_cx: &mut Cx<'_, '_, '_>, _this: NodeKey, _value: f64) -> Result<(), Thrown> {
    Ok(())
}

pub fn get_scroll_left(_cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<f64, Thrown> {
    Ok(0.0)
}

pub fn set_scroll_left(
    _cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
    _value: f64,
) -> Result<(), Thrown> {
    Ok(())
}

pub fn get_scroll_width(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<i32, Thrown> {
    get_client_width(cx, this)
}

pub fn get_scroll_height(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<i32, Thrown> {
    get_client_height(cx, this)
}

pub fn get_client_top(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<i32, Thrown> {
    zero(cx, this)
}

pub fn get_client_left(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<i32, Thrown> {
    zero(cx, this)
}

pub fn get_client_width(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<i32, Thrown> {
    Ok(dimensions::whole(cx, this).unwrap_or_default().0)
}

pub fn get_client_height(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<i32, Thrown> {
    Ok(dimensions::whole(cx, this).unwrap_or_default().1)
}

fn zero(_cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<i32, Thrown> {
    Ok(0)
}

pub fn scroll_into_view(
    _cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
    _arg: Js<'_>,
) -> Result<(), Thrown> {
    Ok(())
}

pub fn get_client_rects(cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<Platform, Thrown> {
    Ok(dom_rect_list::fresh(cx, Vec::new()))
}

pub fn get_bounding_client_rect(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
) -> Result<Platform, Thrown> {
    let (width, height) = dimensions::whole(cx, this).unwrap_or_default();
    let rect = Rect {
        width: f64::from(width),
        height: f64::from(height),
        ..Rect::default()
    };
    Ok(super::dom_rect::platform(cx, rect))
}
