//! `Document`: the DOM Standard's, with what the HTML Standard adds.

// The document includes `ParentNode`, and answers it as any parent does.
pub use crate::native::parent_node::{
    append, get_child_element_count, get_children, get_first_element_child, get_last_element_child,
    prepend, query_selector, query_selector_all, replace_children,
};
use html5ever::tree_builder::QuirksMode;
use stint_dom::{Document, NodeKey, NodeKind};
use url::Url as Parsed;

use crate::glue::{Cx, EventKey, Js, Platform, Thrown};
use crate::native::element;
use crate::native::node_list::{fresh, same};
use crate::platform::AttrData;
use crate::world::{Collection, Interface};

// ---- What the document is ----

pub fn get_implementation<'s>(cx: &mut Cx<'_, 's, '_>, _this: NodeKey) -> Result<Js<'s>, Thrown> {
    kept(cx, "implementation")
}

pub fn get_location<'s>(cx: &mut Cx<'_, 's, '_>, _this: NodeKey) -> Result<Js<'s>, Thrown> {
    kept(cx, "location")
}

pub fn get_url(cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<String, Thrown> {
    Ok(cx.world().url.clone())
}

pub fn get_document_uri(cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<String, Thrown> {
    get_url(cx, _this)
}

pub fn get_origin(cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<String, Thrown> {
    let url = cx.world().url.clone();
    Ok(Parsed::parse(&url)
        .map(|url| url.origin().ascii_serialization())
        .unwrap_or_default())
}

pub fn get_compat_mode(cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<String, Thrown> {
    Ok(cx.read(|_, document| {
        if document.quirks_mode() == QuirksMode::NoQuirks {
            "CSS1Compat"
        } else {
            "BackCompat"
        }
        .to_owned()
    }))
}

pub fn get_character_set(_cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<String, Thrown> {
    Ok("UTF-8".to_owned())
}

pub fn get_charset(_cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<String, Thrown> {
    get_character_set(_cx, _this)
}

pub fn get_input_encoding(_cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<String, Thrown> {
    get_character_set(_cx, _this)
}

pub fn get_content_type(_cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<String, Thrown> {
    Ok("text/html".to_owned())
}

pub fn get_ready_state(cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<String, Thrown> {
    Ok(cx.world().ready_state().as_str().to_owned())
}

pub fn get_domain(cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<String, Thrown> {
    Ok(cx.world().host())
}

pub fn get_referrer(cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<String, Thrown> {
    Ok(cx.world().referrer.clone())
}

pub fn get_default_view<'s>(cx: &mut Cx<'_, 's, '_>, _this: NodeKey) -> Result<Js<'s>, Thrown> {
    Ok(Js(crate::interop::window(cx.scope_mut()).cast()))
}

pub fn get_cookie(cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<String, Thrown> {
    let world = cx.world();
    Ok(world
        .cookies
        .as_ref()
        .map_or_else(String::new, |cookies| cookies.read(&world.url)))
}

pub fn set_cookie(cx: &mut Cx<'_, '_, '_>, _this: NodeKey, value: String) -> Result<(), Thrown> {
    let world = cx.world();
    if let Some(cookies) = &world.cookies {
        cookies.write(&world.url, &value);
    }
    Ok(())
}

pub fn get_visibility_state(_cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<String, Thrown> {
    Ok("visible".to_owned())
}

pub fn get_hidden(_cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<bool, Thrown> {
    Ok(false)
}

// ---- What the document holds ----

pub fn get_doctype(cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<Option<NodeKey>, Thrown> {
    Ok(cx.read(|_, document| {
        document
            .children(document.document_node())
            .find(|child| document.kind(*child) == Some(NodeKind::DocumentType))
    }))
}

pub fn get_document_element(
    cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
) -> Result<Option<NodeKey>, Thrown> {
    Ok(cx.read(|_, document| document.document_element()))
}

pub fn get_head(cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<Option<NodeKey>, Thrown> {
    Ok(cx.read(|_, document| child_of_html(document, "head")))
}

pub fn get_body(cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<Option<NodeKey>, Thrown> {
    Ok(cx.read(|_, document| body_of(document)))
}

pub fn set_body(
    cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
    value: Option<NodeKey>,
) -> Result<(), Thrown> {
    let Some(value) = value else {
        return Err(cx.error("HierarchyRequestError", NOT_A_BODY));
    };
    let replaced = cx.change(|document| {
        if !document.is_html_element(value, "body") && !document.is_html_element(value, "frameset")
        {
            return false;
        }
        match body_of(document) {
            // The body it already has stays where it is.
            Some(old) if old == value => true,
            Some(old) => {
                let Some(parent) = document.parent(old) else {
                    return false;
                };
                document.insert_before(parent, value, Some(old));
                document.remove(old);
                true
            }
            None => match document.document_element() {
                Some(html) => {
                    document.append_child(html, value);
                    true
                }
                None => false,
            },
        }
    });
    if !replaced {
        return Err(cx.error("HierarchyRequestError", NOT_A_BODY));
    }
    Ok(())
}

const NOT_A_BODY: &str = "body must be a body or frameset element";

pub fn get_title(cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<String, Thrown> {
    Ok(cx.read(|_, document| {
        title_element(document)
            .map(|title| document.text_content(title))
            .unwrap_or_default()
    }))
}

pub fn set_title(cx: &mut Cx<'_, '_, '_>, _this: NodeKey, value: String) -> Result<(), Thrown> {
    cx.change(|document| {
        let title = title_element(document).or_else(|| {
            let head = child_of_html(document, "head").or_else(|| {
                let head = document.create_element_html("head");
                let html = document.document_element()?;
                document.insert_before(html, head, document.first_child(html));
                Some(head)
            })?;
            let title = document.create_element_html("title");
            document.append_child(head, title);
            Some(title)
        });
        if let Some(title) = title {
            document.set_text_content(title, &value);
        }
    });
    Ok(())
}

pub fn get_active_element(
    cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
) -> Result<Option<NodeKey>, Thrown> {
    // Nothing is focused, and a browser then says the body.
    Ok(cx.read(|_, document| body_of(document)))
}

pub fn get_current_script(
    cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
) -> Result<Option<NodeKey>, Thrown> {
    Ok(cx.world().current_script())
}

pub fn get_scrolling_element(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
) -> Result<Option<NodeKey>, Thrown> {
    get_document_element(cx, this)
}

pub fn get_fullscreen_element(
    _cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
) -> Result<Option<NodeKey>, Thrown> {
    Ok(None)
}

pub fn get_picture_in_picture_element(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
) -> Result<Option<NodeKey>, Thrown> {
    get_fullscreen_element(cx, this)
}

pub fn get_pointer_lock_element(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
) -> Result<Option<NodeKey>, Thrown> {
    get_fullscreen_element(cx, this)
}

pub fn get_style_sheets(cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<Platform, Thrown> {
    crate::native::style_sheet_list::style_sheets(cx)
}

/// An `[SameObject]` collection of the document: the same object each time.
fn same_html(cx: &mut Cx<'_, '_, '_>, what: Collection) -> Result<Platform, Thrown> {
    same(cx, Interface::HtmlCollection, what)
}

pub fn get_forms(cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<Platform, Thrown> {
    tagged(cx, "form")
}

pub fn get_images(cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<Platform, Thrown> {
    tagged(cx, "img")
}

pub fn get_embeds(cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<Platform, Thrown> {
    tagged(cx, "embed")
}

pub fn get_plugins(cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<Platform, Thrown> {
    tagged(cx, "embed")
}

pub fn get_scripts(cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<Platform, Thrown> {
    tagged(cx, "script")
}

pub fn get_anchors(cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<Platform, Thrown> {
    same_html(cx, Collection::Anchors)
}

pub fn get_links(cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<Platform, Thrown> {
    same_html(cx, Collection::Links)
}

fn tagged(cx: &mut Cx<'_, '_, '_>, tag: &str) -> Result<Platform, Thrown> {
    let root = cx.read(|_, document| document.document_node());
    same_html(
        cx,
        Collection::Tag {
            root,
            tag: tag.to_owned(),
        },
    )
}

/// The first child of the document element with this tag name.
fn child_of_html(document: &Document, tag: &str) -> Option<NodeKey> {
    let html = document.document_element()?;
    document
        .children(html)
        .find(|child| document.is_html_element(*child, tag))
}

pub(crate) fn body_of(document: &Document) -> Option<NodeKey> {
    child_of_html(document, "body").or_else(|| child_of_html(document, "frameset"))
}

/// The document's `title` element, wherever it is.
fn title_element(document: &Document) -> Option<NodeKey> {
    document
        .elements_by_tag_name(document.document_node(), "title")
        .into_iter()
        .find(|node| document.is_connected(*node))
}

/// An object the realm keeps by name, as it is.
fn kept<'s>(cx: &mut Cx<'_, 's, '_>, name: &str) -> Result<Js<'s>, Thrown> {
    let kept = cx.world().object(name);
    let value = match kept {
        Some(kept) => crate::interop::local(cx.scope_mut(), &kept).cast(),
        None => crate::interop::null(cx.scope_mut()),
    };
    Ok(Js(value))
}

// ---- Finding and making ----

pub fn get_element_by_id(
    cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
    id: String,
) -> Result<Option<NodeKey>, Thrown> {
    Ok(cx.read(|_, document| document.element_by_id(&id)))
}

pub fn get_elements_by_tag_name(
    cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
    qualified_name: String,
) -> Result<Platform, Thrown> {
    let root = cx.read(|_, document| document.document_node());
    fresh(
        cx,
        Interface::HtmlCollection,
        Collection::Tag {
            root,
            tag: qualified_name.to_ascii_lowercase(),
        },
    )
}

pub fn get_elements_by_class_name(
    cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
    class_names: String,
) -> Result<Platform, Thrown> {
    let root = cx.read(|_, document| document.document_node());
    fresh(
        cx,
        Interface::HtmlCollection,
        Collection::Class {
            root,
            class: class_names,
        },
    )
}

pub fn get_elements_by_name(
    cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
    element_name: String,
) -> Result<Platform, Thrown> {
    fresh(cx, Interface::NodeList, Collection::Name(element_name))
}

pub fn create_element(
    cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
    local_name: String,
    _options: Js<'_>,
) -> Result<NodeKey, Thrown> {
    if !valid_tag(&local_name) {
        return Err(cx.error("InvalidCharacterError", "not a valid tag name"));
    }
    Ok(cx.change(|document| document.create_element_html(&local_name.to_ascii_lowercase())))
}

pub fn create_element_ns(
    cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
    namespace: Option<String>,
    qualified_name: String,
    _options: Js<'_>,
) -> Result<NodeKey, Thrown> {
    let namespace = namespace.unwrap_or_default();
    let (prefix, local) = match qualified_name.split_once(':') {
        Some((prefix, local)) => (Some(prefix), local),
        None => (None, qualified_name.as_str()),
    };
    if !valid_tag(local) {
        return Err(cx.error("InvalidCharacterError", "not a valid name"));
    }
    let name = html5ever::QualName::new(
        prefix.map(html5ever::Prefix::from),
        html5ever::Namespace::from(namespace.as_str()),
        html5ever::LocalName::from(local),
    );
    Ok(cx.change(|document| document.create_element(name)))
}

/// An `Attr` not on any element yet, as a script makes one to pass to
/// `setAttributeNode`.
pub fn create_attribute(
    cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
    local_name: String,
) -> Result<Platform, Thrown> {
    if !crate::native::attr::valid_local_name(&local_name) {
        return Err(cx.error(
            "InvalidCharacterError",
            format!(
                "Failed to execute 'createAttribute' on 'Document': '{local_name}' is not a valid attribute name."
            ),
        ));
    }
    Ok(element::detached(
        cx,
        AttrData {
            element: None,
            namespace: String::new(),
            prefix: None,
            local: local_name,
            value: String::new(),
        },
    ))
}

/// The same, with a namespace and a qualified name.
pub fn create_attribute_ns(
    cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
    namespace: Option<String>,
    qualified_name: String,
) -> Result<Platform, Thrown> {
    let namespace = namespace.unwrap_or_default();
    let (prefix, local) = match qualified_name.split_once(':') {
        Some((prefix, local)) => (Some(prefix.to_owned()), local.to_owned()),
        None => (None, qualified_name.clone()),
    };
    if prefix
        .as_deref()
        .is_some_and(|prefix| !crate::native::attr::valid_local_name(prefix))
        || !crate::native::attr::valid_local_name(&local)
    {
        return Err(cx.error(
            "InvalidCharacterError",
            format!(
                "Failed to execute 'createAttributeNS' on 'Document': '{qualified_name}' is not a valid attribute name."
            ),
        ));
    }
    if prefix.is_some() && namespace.is_empty() {
        return Err(cx.error(
            "NamespaceError",
            format!(
                "Failed to execute 'createAttributeNS' on 'Document': '{qualified_name}' has a prefix but no namespace."
            ),
        ));
    }
    Ok(element::detached(
        cx,
        AttrData {
            element: None,
            namespace,
            prefix,
            local,
            value: String::new(),
        },
    ))
}

pub fn create_text_node(
    cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
    data: String,
) -> Result<NodeKey, Thrown> {
    Ok(cx.change(|document| document.create_text_node(&data)))
}

pub fn create_comment(
    cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
    data: String,
) -> Result<NodeKey, Thrown> {
    Ok(cx.change(|document| document.create_comment(&data)))
}

pub fn create_document_fragment(
    cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
) -> Result<NodeKey, Thrown> {
    Ok(cx.change(|document| document.create_document_fragment()))
}

pub fn create_event(
    cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
    interface_name: String,
) -> Result<EventKey, Thrown> {
    let interface = match interface_name.to_ascii_lowercase().as_str() {
        "event" | "events" | "htmlevents" => Interface::Event,
        "customevent" => Interface::CustomEvent,
        "uievent" | "uievents" => Interface::UiEvent,
        "mouseevent" | "mouseevents" => Interface::MouseEvent,
        "keyboardevent" => Interface::KeyboardEvent,
        _ => {
            return Err(cx.error(
                "NotSupportedError",
                format!(
                    "Failed to execute 'createEvent' on 'Document': The provided event type ('{interface_name}') does not exist."
                ),
            ));
        }
    };
    crate::native::events::create(cx, interface)
}

pub fn import_node(
    cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
    node: NodeKey,
    deep: bool,
) -> Result<NodeKey, Thrown> {
    let copy = cx.change(|document| {
        if deep {
            document.clone_subtree(node)
        } else {
            crate::native::node::shallow_copy(document, node)
        }
    });
    copy.ok_or_else(|| cx.throw("cannot import a document"))
}

pub fn adopt_node(
    cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
    node: NodeKey,
) -> Result<NodeKey, Thrown> {
    let is_document = cx.read(|_, document| document.kind(node) == Some(NodeKind::Document));
    if is_document {
        return Err(cx.error("HierarchyRequestError", "cannot adopt a document"));
    }
    Ok(node)
}

/// Whether a tag name is one an element can have.
fn valid_tag(name: &str) -> bool {
    !name.is_empty()
        && !name
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '/' | '>' | '<'))
}

// ---- What there is no layout for ----

pub fn has_focus(_cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<bool, Thrown> {
    Ok(true)
}

pub fn element_from_point(
    _cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
    _x: f64,
    _y: f64,
) -> Result<Option<NodeKey>, Thrown> {
    Ok(None)
}

pub fn elements_from_point(
    _cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
    _x: f64,
    _y: f64,
) -> Result<Vec<NodeKey>, Thrown> {
    Ok(Vec::new())
}

pub fn exec_command(
    _cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
    _command_id: String,
    _show_ui: bool,
    _value: String,
) -> Result<bool, Thrown> {
    Ok(false)
}

pub fn query_command_supported(
    _cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
    _command_id: String,
) -> Result<bool, Thrown> {
    Ok(false)
}

/// `open()`: once the document has loaded, empties it for another.
pub fn open(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<NodeKey, Thrown> {
    let may = cx.world().may_rewrite();
    if may {
        cx.world_mut().rewrite();
    }
    Ok(this)
}

pub fn close(cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<(), Thrown> {
    cx.world_mut().rewritten();
    Ok(())
}

// ---- Writing the document ----

pub fn write(cx: &mut Cx<'_, '_, '_>, _this: NodeKey, text: Vec<String>) -> Result<(), Thrown> {
    put(cx, text.concat());
    Ok(())
}

pub fn writeln(cx: &mut Cx<'_, '_, '_>, _this: NodeKey, text: Vec<String>) -> Result<(), Thrown> {
    let mut text = text.concat();
    text.push('\n');
    put(cx, text);
    Ok(())
}

/// Write to the document: where the parser is while it is being read, and
/// in place of what there was once it has loaded.
fn put(cx: &mut Cx<'_, '_, '_>, text: String) {
    if cx.world().is_parsing() && !cx.world().is_rewriting() {
        cx.world_mut().write(text);
        return;
    }
    if !cx.world().is_rewriting() {
        if !cx.world().may_rewrite() {
            let why = "document.write() had no effect: the document is closed";
            cx.world_mut().log(crate::Level::Warn, why.into());
            return;
        }
        cx.world_mut().rewrite();
    }
    // A script runs where it is, and may write there itself.
    let mut rest = text.as_str();
    while !rest.is_empty() {
        let (now, then) = rest.split_at(script_end(rest));
        rest = then;
        crate::interop::feed(cx.scope, now);
        let made = {
            let mut world = cx.world_mut();
            world.sync_scripts();
            world.inline_scripts()
        };
        for script in made {
            crate::hooks::run_inserted(cx.scope, script);
        }
    }
}

/// Up to where the first `</script>` ends, or all of it.
fn script_end(text: &str) -> usize {
    let bytes = text.as_bytes();
    let tag = bytes
        .windows(8)
        .position(|part| part.eq_ignore_ascii_case(b"</script"));
    let end = tag.and_then(|tag| Some(tag + text[tag..].find('>')? + 1));
    end.unwrap_or(text.len())
}

// ---- The `on*` attributes of `GlobalEventHandlers` ----

macro_rules! handlers {
    ($($get:ident, $set:ident, $kind:literal;)*) => {
        $(
            #[doc = concat!("The `on", $kind, "` handler of the document.")]
            pub fn $get<'s>(cx: &mut Cx<'_, 's, '_>, this: NodeKey) -> Result<Js<'s>, Thrown> {
                crate::native::events::handler(cx, this, $kind)
            }

            #[doc = concat!("Set the `on", $kind, "` handler of the document.")]
            pub fn $set<'s>(
                cx: &mut Cx<'_, 's, '_>,
                this: NodeKey,
                value: Js<'s>,
            ) -> Result<(), Thrown> {
                crate::native::events::set_handler(cx, this, $kind, value)
            }
        )*
    };
}

handlers! {
    get_onabort, set_onabort, "abort";
    get_onanimationcancel, set_onanimationcancel, "animationcancel";
    get_onanimationend, set_onanimationend, "animationend";
    get_onanimationiteration, set_onanimationiteration, "animationiteration";
    get_onanimationstart, set_onanimationstart, "animationstart";
    get_onauxclick, set_onauxclick, "auxclick";
    get_onbeforeinput, set_onbeforeinput, "beforeinput";
    get_onbeforematch, set_onbeforematch, "beforematch";
    get_onbeforetoggle, set_onbeforetoggle, "beforetoggle";
    get_onblur, set_onblur, "blur";
    get_oncancel, set_oncancel, "cancel";
    get_oncanplay, set_oncanplay, "canplay";
    get_oncanplaythrough, set_oncanplaythrough, "canplaythrough";
    get_onchange, set_onchange, "change";
    get_onclick, set_onclick, "click";
    get_onclose, set_onclose, "close";
    get_oncommand, set_oncommand, "command";
    get_oncontentvisibilityautostatechange, set_oncontentvisibilityautostatechange, "contentvisibilityautostatechange";
    get_oncontextlost, set_oncontextlost, "contextlost";
    get_oncontextmenu, set_oncontextmenu, "contextmenu";
    get_oncontextrestored, set_oncontextrestored, "contextrestored";
    get_oncopy, set_oncopy, "copy";
    get_oncuechange, set_oncuechange, "cuechange";
    get_oncut, set_oncut, "cut";
    get_ondblclick, set_ondblclick, "dblclick";
    get_ondrag, set_ondrag, "drag";
    get_ondragend, set_ondragend, "dragend";
    get_ondragenter, set_ondragenter, "dragenter";
    get_ondragleave, set_ondragleave, "dragleave";
    get_ondragover, set_ondragover, "dragover";
    get_ondragstart, set_ondragstart, "dragstart";
    get_ondrop, set_ondrop, "drop";
    get_ondurationchange, set_ondurationchange, "durationchange";
    get_onemptied, set_onemptied, "emptied";
    get_onended, set_onended, "ended";
    get_onerror, set_onerror, "error";
    get_onfocus, set_onfocus, "focus";
    get_onfocusin, set_onfocusin, "focusin";
    get_onfocusout, set_onfocusout, "focusout";
    get_onformdata, set_onformdata, "formdata";
    get_onfullscreenchange, set_onfullscreenchange, "fullscreenchange";
    get_ongotpointercapture, set_ongotpointercapture, "gotpointercapture";
    get_oninput, set_oninput, "input";
    get_oninvalid, set_oninvalid, "invalid";
    get_onkeydown, set_onkeydown, "keydown";
    get_onkeypress, set_onkeypress, "keypress";
    get_onkeyup, set_onkeyup, "keyup";
    get_onload, set_onload, "load";
    get_onloadeddata, set_onloadeddata, "loadeddata";
    get_onloadedmetadata, set_onloadedmetadata, "loadedmetadata";
    get_onloadstart, set_onloadstart, "loadstart";
    get_onlostpointercapture, set_onlostpointercapture, "lostpointercapture";
    get_onmousedown, set_onmousedown, "mousedown";
    get_onmouseenter, set_onmouseenter, "mouseenter";
    get_onmouseleave, set_onmouseleave, "mouseleave";
    get_onmousemove, set_onmousemove, "mousemove";
    get_onmouseout, set_onmouseout, "mouseout";
    get_onmouseover, set_onmouseover, "mouseover";
    get_onmouseup, set_onmouseup, "mouseup";
    get_onpaste, set_onpaste, "paste";
    get_onpause, set_onpause, "pause";
    get_onplay, set_onplay, "play";
    get_onplaying, set_onplaying, "playing";
    get_onpointercancel, set_onpointercancel, "pointercancel";
    get_onpointerdown, set_onpointerdown, "pointerdown";
    get_onpointerenter, set_onpointerenter, "pointerenter";
    get_onpointerleave, set_onpointerleave, "pointerleave";
    get_onpointermove, set_onpointermove, "pointermove";
    get_onpointerout, set_onpointerout, "pointerout";
    get_onpointerover, set_onpointerover, "pointerover";
    get_onpointerrawupdate, set_onpointerrawupdate, "pointerrawupdate";
    get_onpointerup, set_onpointerup, "pointerup";
    get_onprogress, set_onprogress, "progress";
    get_onratechange, set_onratechange, "ratechange";
    get_onreset, set_onreset, "reset";
    get_onresize, set_onresize, "resize";
    get_onscroll, set_onscroll, "scroll";
    get_onscrollend, set_onscrollend, "scrollend";
    get_onsecuritypolicyviolation, set_onsecuritypolicyviolation, "securitypolicyviolation";
    get_onseeked, set_onseeked, "seeked";
    get_onseeking, set_onseeking, "seeking";
    get_onselect, set_onselect, "select";
    get_onselectionchange, set_onselectionchange, "selectionchange";
    get_onselectstart, set_onselectstart, "selectstart";
    get_onslotchange, set_onslotchange, "slotchange";
    get_onstalled, set_onstalled, "stalled";
    get_onsubmit, set_onsubmit, "submit";
    get_onsuspend, set_onsuspend, "suspend";
    get_ontimeupdate, set_ontimeupdate, "timeupdate";
    get_ontoggle, set_ontoggle, "toggle";
    get_ontransitioncancel, set_ontransitioncancel, "transitioncancel";
    get_ontransitionend, set_ontransitionend, "transitionend";
    get_ontransitionrun, set_ontransitionrun, "transitionrun";
    get_ontransitionstart, set_ontransitionstart, "transitionstart";
    get_onvolumechange, set_onvolumechange, "volumechange";
    get_onwaiting, set_onwaiting, "waiting";
    get_onwheel, set_onwheel, "wheel";
}
