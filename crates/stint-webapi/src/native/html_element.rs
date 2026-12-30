//! `HTMLElement`: the HTML Standard's, with what reaches it through its
//! mixins, and the attributes the element interfaces reflect until there
//! is an interface for each kind of element.

use stint_dom::{Document, NodeKey};

use crate::glue::{Cx, Js, Platform, Thrown};
use crate::world::Interface;

// ---- What an `iframe` shows ----

/// The frame the element shows, when it is an `iframe` showing one.
fn shown_frame(cx: &Cx<'_, '_, '_>, this: NodeKey) -> Option<crate::frames::Frame> {
    let world = cx.world();
    world
        .with_document(|document| {
            document.is_html_element(this, "iframe") && document.is_connected(this)
        })
        .then(|| world.frames.child(this))
        .flatten()
}

/// The window of the frame an `iframe` shows, as the element's own frame
/// may have it: `null` for another element, and for one showing no frame.
pub fn get_content_window<'s>(cx: &mut Cx<'_, 's, '_>, this: NodeKey) -> Result<Js<'s>, Thrown> {
    let shown = shown_frame(cx, this);
    Ok(match shown {
        Some(frame) => Js(crate::frames::reach(cx.scope_mut(), frame.realm).cast()),
        None => Js(crate::interop::null(cx.scope_mut()).cast()),
    })
}

/// The document of the frame an `iframe` shows, which only its own frame
/// reaches, the two being of one origin; `null` otherwise. It is a node of
/// that frame, so that frame wraps it.
pub fn get_content_document<'s>(cx: &mut Cx<'_, 's, '_>, this: NodeKey) -> Result<Js<'s>, Thrown> {
    let shown =
        shown_frame(cx, this).filter(|frame| crate::interop::reaches(cx.scope(), frame.realm));
    let document = shown.and_then(|frame| {
        let key = crate::interop::world_in(cx.scope(), frame.realm).document_node();
        crate::interop::wrap_node_in(cx.scope_mut(), frame.realm, key)
    });
    Ok(match document {
        Some(document) => Js(document.cast()),
        None => Js(crate::interop::null(cx.scope_mut()).cast()),
    })
}

// ---- What hangs off it ----

pub fn get_style(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<Platform, Thrown> {
    Ok(Platform {
        interface: Interface::CssStyleDeclaration,
        key: cx
            .world_mut()
            .platform_objects
            .facet(Interface::CssStyleDeclaration, this),
    })
}

pub fn get_dataset(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<Platform, Thrown> {
    Ok(Platform {
        interface: Interface::DomStringMap,
        key: cx
            .world_mut()
            .platform_objects
            .facet(Interface::DomStringMap, this),
    })
}

// ---- Text as a page reads it ----

pub fn get_inner_text(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    // Each block is a line, with none left over at the end.
    let text = cx.read(|_, document| {
        // What is not drawn has no lines, and is read as it was written.
        if stint_dom::Styles::default().state(document, this).0 {
            stint_dom::to_text(document, Some(this))
        } else {
            document.text_content(this)
        }
    });
    Ok(text.strip_suffix('\n').unwrap_or(&text).to_owned())
}

pub fn set_inner_text(cx: &mut Cx<'_, '_, '_>, this: NodeKey, value: String) -> Result<(), Thrown> {
    // Each line break of the text is a `br`.
    let value = value.replace("\r\n", "\n").replace('\r', "\n");
    cx.change(|document| {
        document.clear_children(this);
        for (index, line) in value.split('\n').enumerate() {
            if index > 0 {
                let br = document.create_element(stint_dom::html_name("br"));
                document.append_child(this, br);
            }
            if !line.is_empty() {
                let text = document.create_text_node(line);
                document.append_child(this, text);
            }
        }
    });
    Ok(())
}

pub fn get_outer_text(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    get_inner_text(cx, this)
}

pub fn set_outer_text(cx: &mut Cx<'_, '_, '_>, this: NodeKey, value: String) -> Result<(), Thrown> {
    set_inner_text(cx, this, value)
}

// ---- Position ----
//
// Only explicitly sized boxes have dimensions without layout.

pub fn get_offset_parent(
    _cx: &mut Cx<'_, '_, '_>,
    _this: NodeKey,
) -> Result<Option<NodeKey>, Thrown> {
    Ok(None)
}

pub fn get_offset_top(_cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<i32, Thrown> {
    Ok(0)
}

pub fn get_offset_left(_cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<i32, Thrown> {
    Ok(0)
}

pub fn get_offset_width(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<i32, Thrown> {
    Ok(super::dimensions::offsets(cx, this).0)
}

pub fn get_offset_height(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<i32, Thrown> {
    Ok(super::dimensions::offsets(cx, this).1)
}

// ---- Acting on it ----

pub fn click(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<(), Thrown> {
    crate::native::node::fire_on(cx.scope_mut(), this, "click", Interface::MouseEvent)
}

/// Nothing can be focused here, so nothing is.
pub fn focus(_cx: &mut Cx<'_, '_, '_>, _this: NodeKey, _options: Js<'_>) -> Result<(), Thrown> {
    Ok(())
}

pub fn blur(_cx: &mut Cx<'_, '_, '_>, _this: NodeKey) -> Result<(), Thrown> {
    Ok(())
}

// ---- Reflected attributes ----

/// How a property reads and writes the attribute behind it.
#[derive(Clone, Copy)]
enum Reflected {
    /// The attribute's value, as it is.
    Text(&'static str),
    /// Set when true, gone when false.
    Bool(&'static str),
    /// The attribute's value as an integer, or `missing` when it is not
    /// one or is not there.
    Number(&'static str, i32),
    /// The attribute's value as a URL, read back absolute.
    Url(&'static str),
    /// An enumerated attribute of `yes` and `no` behind a boolean: `yes`
    /// when the value is `yes`, else `no`; read as `default` when it is
    /// not there.
    Toggle {
        attribute: &'static str,
        yes: &'static str,
        no: &'static str,
        default: bool,
    },
    /// `tabindex`: a number, where the default removes the attribute.
    TabIndex,
}

fn text(cx: &mut Cx<'_, '_, '_>, this: NodeKey, of: Reflected) -> Result<String, Thrown> {
    let Reflected::Text(attribute) = of else {
        return Err(cx.throw("Illegal invocation"));
    };
    Ok(cx.read(|_, document| {
        document
            .attribute(this, attribute)
            .unwrap_or_default()
            .to_owned()
    }))
}

fn boolean(cx: &mut Cx<'_, '_, '_>, this: NodeKey, of: Reflected) -> Result<bool, Thrown> {
    let read = match of {
        Reflected::Bool("async") if is_script(cx, this) => cx.world().is_async(this),
        Reflected::Bool(attribute) => {
            cx.read(|_, document| document.has_attribute(this, attribute))
        }
        Reflected::Toggle { attribute, yes, .. } => cx.read(|_, document| {
            document
                .attribute(this, attribute)
                .is_some_and(|value| value.eq_ignore_ascii_case(yes))
        }),
        _ => return Err(cx.throw("Illegal invocation")),
    };
    Ok(read)
}

fn is_script(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> bool {
    cx.read(|_, document| document.is_html_element(this, "script"))
}

fn toggle_default(of: Reflected) -> bool {
    match of {
        Reflected::Toggle { default, .. } => default,
        _ => false,
    }
}

fn integer(cx: &mut Cx<'_, '_, '_>, this: NodeKey, of: Reflected) -> Result<i32, Thrown> {
    let (attribute, missing) = match of {
        Reflected::Number(attribute, missing) => (attribute, missing),
        Reflected::TabIndex => ("tabindex", 0),
        _ => return Err(cx.throw("Illegal invocation")),
    };
    Ok(cx.read(|_, document| {
        document
            .attribute(this, attribute)
            .and_then(|text| text.trim().parse::<f64>().ok())
            .map_or(missing, |number| number as i32)
    }))
}

fn url(cx: &mut Cx<'_, '_, '_>, this: NodeKey, of: Reflected) -> Result<String, Thrown> {
    let Reflected::Url(attribute) = of else {
        return Err(cx.throw("Illegal invocation"));
    };
    let found = cx.read(|_, document| document.attribute(this, attribute).map(str::to_owned));
    Ok(match found {
        Some(url) => cx.world().resolve(&url).unwrap_or(url),
        None => String::new(),
    })
}

fn write_text(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    of: Reflected,
    value: String,
) -> Result<(), Thrown> {
    let attribute = match of {
        Reflected::Text(attribute) | Reflected::Url(attribute) => attribute,
        _ => return Err(cx.throw("Illegal invocation")),
    };
    // A URL that is nothing removes the attribute, as a browser's does.
    if matches!(of, Reflected::Url(_)) && value.is_empty() {
        cx.change(|document| document.remove_attribute(this, attribute));
    } else {
        cx.change(|document| document.set_attribute_html(this, attribute, &value));
    }
    queue_script_for(cx, this, attribute);
    Ok(())
}

/// A `src` on a script that is already in the document starts it.
fn queue_script_for(cx: &mut Cx<'_, '_, '_>, this: NodeKey, attribute: &str) {
    if attribute != "src" {
        return;
    }
    let script = cx.read(|_, document| {
        document.is_html_element(this, "script") && document.is_connected(this)
    });
    if script {
        cx.world_mut().queue_script(this);
    }
}

fn write_boolean(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    of: Reflected,
    value: bool,
) -> Result<(), Thrown> {
    match of {
        Reflected::Bool(attribute) => {
            let write = |document: &mut Document| {
                if value {
                    document.set_attribute_html(this, attribute, "");
                } else {
                    document.remove_attribute(this, attribute);
                }
            };
            // Whether a field is ticked or chosen is a state, not markup.
            if matches!(attribute, "checked" | "selected") {
                cx.change(|document| document.quietly(write));
            } else {
                cx.change(write);
            }
            if attribute == "async" && is_script(cx, this) {
                cx.world_mut().set_async(this, value);
            }
        }
        Reflected::Toggle {
            attribute, yes, no, ..
        } => {
            let text = if value { yes } else { no };
            cx.change(|document| document.set_attribute_html(this, attribute, text));
        }
        _ => return Err(cx.throw("Illegal invocation")),
    }
    Ok(())
}

fn write_integer(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    of: Reflected,
    value: i32,
) -> Result<(), Thrown> {
    match of {
        Reflected::Number(attribute, _) => {
            cx.change(|document| document.set_attribute_html(this, attribute, &value.to_string()));
        }
        // The default is no attribute at all.
        Reflected::TabIndex if value == 0 => {
            cx.change(|document| document.remove_attribute(this, "tabindex"));
        }
        Reflected::TabIndex => {
            cx.change(|document| document.set_attribute_html(this, "tabindex", &value.to_string()));
        }
        _ => return Err(cx.throw("Illegal invocation")),
    }
    Ok(())
}

/// An attribute the IDL reads as `boolean` although the attribute is an
/// enumerated one: the default comes back when it is not there.
fn toggle_read(cx: &mut Cx<'_, '_, '_>, this: NodeKey, of: Reflected) -> Result<bool, Thrown> {
    let missing = toggle_default(of);
    let there = cx.read(|_, document| match of {
        Reflected::Toggle { attribute, .. } => document.has_attribute(this, attribute),
        _ => false,
    });
    if !there {
        return Ok(missing);
    }
    boolean(cx, this, of)
}

macro_rules! reflected {
    ($($get:ident, $set:ident: $type:ty = $read:ident / $write:ident ($how:expr));* $(;)?) => {
        $(
            /// The attribute behind the property, as the IDL reads it.
            pub fn $get(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<$type, Thrown> {
                $read(cx, this, $how)
            }

            /// Write the attribute behind the property.
            pub fn $set(cx: &mut Cx<'_, '_, '_>, this: NodeKey, value: $type) -> Result<(), Thrown> {
                $write(cx, this, $how, value)
            }
        )*
    };
}

reflected! {
    get_title, set_title: String = text / write_text (Reflected::Text("title"));
    get_lang, set_lang: String = text / write_text (Reflected::Text("lang"));
    get_dir, set_dir: String = text / write_text (Reflected::Text("dir"));
    get_access_key, set_access_key: String = text / write_text (Reflected::Text("accesskey"));
    get_hidden, set_hidden: bool = boolean / write_boolean (Reflected::Bool("hidden"));
    get_autofocus, set_autofocus: bool = boolean / write_boolean (Reflected::Bool("autofocus"));
    get_autocapitalize, set_autocapitalize: String = text / write_text (Reflected::Text("autocapitalize"));
    get_autocomplete, set_autocomplete: String = text / write_text (Reflected::Text("autocomplete"));
    get_enter_key_hint, set_enter_key_hint: String = text / write_text (Reflected::Text("enterkeyhint"));
    get_nonce, set_nonce: String = text / write_text (Reflected::Text("nonce"));
    get_inert, set_inert: bool = boolean / write_boolean (Reflected::Bool("inert"));
    get_translate, set_translate: bool = toggle_read / write_boolean (
        Reflected::Toggle { attribute: "translate", yes: "yes", no: "no", default: true }
    );
    get_draggable, set_draggable: bool = toggle_read / write_boolean (
        Reflected::Toggle { attribute: "draggable", yes: "true", no: "false", default: false }
    );
    get_spellcheck, set_spellcheck: bool = toggle_read / write_boolean (
        Reflected::Toggle { attribute: "spellcheck", yes: "true", no: "false", default: false }
    );
    get_tab_index, set_tab_index: i32 = integer / write_integer (Reflected::TabIndex);
    get_col_span, set_col_span: u32 = unsigned / write_unsigned (Reflected::Number("colspan", 1));
    get_row_span, set_row_span: u32 = unsigned / write_unsigned (Reflected::Number("rowspan", 1));
    get_max_length, set_max_length: i32 = integer / write_integer (Reflected::Number("maxlength", -1));
    get_href, set_href: String = url / write_text (Reflected::Url("href"));
    get_poster, set_poster: String = url / write_text (Reflected::Url("poster"));
    get_src, set_src: String = url / write_text (Reflected::Url("src"));
    get_alt, set_alt: String = text / write_text (Reflected::Text("alt"));
    get_auto_complete, set_auto_complete: String = text / write_text (Reflected::Text("autocomplete"));
    get_content_editable, set_content_editable: String = text / write_text (Reflected::Text("contenteditable"));
    get_cross_origin, set_cross_origin: String = text / write_text (Reflected::Text("crossorigin"));
    get_download, set_download: String = text / write_text (Reflected::Text("download"));
    get_height, set_height: String = text / write_text (Reflected::Text("height"));
    get_html_for, set_html_for: String = text / write_text (Reflected::Text("for"));
    get_input_mode, set_input_mode: String = text / write_text (Reflected::Text("inputmode"));
    get_integrity, set_integrity: String = text / write_text (Reflected::Text("integrity"));
    get_kind, set_kind: String = text / write_text (Reflected::Text("kind"));
    get_label, set_label: String = text / write_text (Reflected::Text("label"));
    get_loading, set_loading: String = text / write_text (Reflected::Text("loading"));
    get_max, set_max: String = text / write_text (Reflected::Text("max"));
    get_media, set_media: String = text / write_text (Reflected::Text("media"));
    get_method, set_method: String = text / write_text (Reflected::Text("method"));
    get_min, set_min: String = text / write_text (Reflected::Text("min"));
    get_name, set_name: String = text / write_text (Reflected::Text("name"));
    get_pattern, set_pattern: String = text / write_text (Reflected::Text("pattern"));
    get_placeholder, set_placeholder: String = text / write_text (Reflected::Text("placeholder"));
    get_preload, set_preload: String = text / write_text (Reflected::Text("preload"));
    get_ref, set_ref: String = text / write_text (Reflected::Text("ref"));
    get_referrer_policy, set_referrer_policy: String = text / write_text (Reflected::Text("referrerpolicy"));
    get_rel, set_rel: String = text / write_text (Reflected::Text("rel"));
    get_role, set_role: String = text / write_text (Reflected::Text("role"));
    get_sizes, set_sizes: String = text / write_text (Reflected::Text("sizes"));
    get_src_set, set_src_set: String = text / write_text (Reflected::Text("srcset"));
    get_start, set_start: String = text / write_text (Reflected::Text("start"));
    get_step, set_step: String = text / write_text (Reflected::Text("step"));
    get_target, set_target: String = text / write_text (Reflected::Text("target"));
    get_type_attribute, set_type: String = text / write_text (Reflected::Text("type"));
    get_use_map, set_use_map: String = text / write_text (Reflected::Text("usemap"));
    get_width, set_width: String = text / write_text (Reflected::Text("width"));
    get_async, set_async: bool = boolean / write_boolean (Reflected::Bool("async"));
    get_autoplay, set_autoplay: bool = boolean / write_boolean (Reflected::Bool("autoplay"));
    get_checked, set_checked: bool = boolean / write_boolean (Reflected::Bool("checked"));
    get_controls, set_controls: bool = boolean / write_boolean (Reflected::Bool("controls"));
    get_defer, set_defer: bool = boolean / write_boolean (Reflected::Bool("defer"));
    get_disabled, set_disabled: bool = boolean / write_boolean (Reflected::Bool("disabled"));
    get_loop, set_loop: bool = boolean / write_boolean (Reflected::Bool("loop"));
    get_multiple, set_multiple: bool = boolean / write_boolean (Reflected::Bool("multiple"));
    get_muted, set_muted: bool = boolean / write_boolean (Reflected::Bool("muted"));
    get_no_validate, set_no_validate: bool = boolean / write_boolean (Reflected::Bool("novalidate"));
    get_plays_inline, set_plays_inline: bool = boolean / write_boolean (Reflected::Bool("playsinline"));
    get_read_only, set_read_only: bool = boolean / write_boolean (Reflected::Bool("readonly"));
    get_required, set_required: bool = boolean / write_boolean (Reflected::Bool("required"));
    get_reversed, set_reversed: bool = boolean / write_boolean (Reflected::Bool("reversed"));
}

/// `type`, which a control has whatever its attribute says.
pub fn get_type(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    const INPUTS: [&str; 22] = [
        "button",
        "checkbox",
        "color",
        "date",
        "datetime-local",
        "email",
        "file",
        "hidden",
        "image",
        "month",
        "number",
        "password",
        "radio",
        "range",
        "reset",
        "search",
        "submit",
        "tel",
        "text",
        "time",
        "url",
        "week",
    ];
    let written = get_type_attribute(cx, this)?;
    Ok(cx.read(|_, document| {
        let is = |tag: &str| document.is_html_element(this, tag);
        let known = |kinds: &[&str], missing: &str| {
            kinds
                .iter()
                .find(|kind| written.eq_ignore_ascii_case(kind))
                .map_or_else(|| missing.to_owned(), |kind| (*kind).to_owned())
        };
        if is("input") {
            known(&INPUTS, "text")
        } else if is("button") {
            known(&["reset", "button"], "submit")
        } else if is("select") {
            let many = document.has_attribute(this, "multiple");
            format!("select-{}", if many { "multiple" } else { "one" })
        } else if let Some(tag) = ["textarea", "fieldset", "output"]
            .iter()
            .find(|tag| is(tag))
        {
            (*tag).to_owned()
        } else {
            written
        }
    }))
}

// ---- What a control holds ----

/// The select an option is in, directly or through its group.
fn select_of(document: &Document, option: NodeKey) -> Option<NodeKey> {
    let mut parent = document.parent(option)?;
    if document.is_html_element(parent, "optgroup") {
        parent = document.parent(parent)?;
    }
    document.is_html_element(parent, "select").then_some(parent)
}

/// The option a select shows: the last one marked, or else the first that
/// can be chosen, as long as only one can be.
fn chosen(document: &Document, select: NodeKey) -> Option<NodeKey> {
    let options = document.elements_by_tag_name(select, "option");
    let marked = |option: &&NodeKey| document.has_attribute(**option, "selected");
    if document.has_attribute(select, "multiple") {
        return options.iter().find(marked).copied();
    }
    options.iter().rfind(marked).copied().or_else(|| {
        options
            .into_iter()
            .find(|option| !document.has_attribute(*option, "disabled"))
    })
}

fn option_value(document: &Document, option: NodeKey) -> String {
    match document.attribute(option, "value") {
        Some(value) => value.to_owned(),
        None => document
            .text_content(option)
            .split_ascii_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
    }
}

fn unmark(document: &mut Document, select: NodeKey) {
    for option in document.elements_by_tag_name(select, "option") {
        document.remove_attribute(option, "selected");
    }
}

pub fn get_value(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    Ok(cx.read(|_, document| {
        if document.is_html_element(this, "select") {
            return chosen(document, this)
                .map(|option| option_value(document, option))
                .unwrap_or_default();
        }
        if document.is_html_element(this, "option") {
            return option_value(document, this);
        }
        match document.attribute(this, "value") {
            Some(value) => value.to_owned(),
            None if document.is_html_element(this, "textarea") => document.text_content(this),
            None => String::new(),
        }
    }))
}

pub fn set_value(cx: &mut Cx<'_, '_, '_>, this: NodeKey, value: String) -> Result<(), Thrown> {
    let is = |document: &Document, tag: &str| document.is_html_element(this, tag);
    let (select, field) = cx.read(|_, document| {
        let field = is(document, "input") || is(document, "textarea");
        (is(document, "select"), field)
    });
    // What a field holds is a state, not markup.
    if field {
        cx.change(|document| {
            document.quietly(|document| document.set_attribute_html(this, "value", &value));
        });
        return Ok(());
    }
    if !select {
        return write_text(cx, this, Reflected::Text("value"), value);
    }
    cx.change(|document| {
        document.quietly(|document| {
            unmark(document, this);
            let options = document.elements_by_tag_name(this, "option");
            let found = options
                .into_iter()
                .find(|option| option_value(document, *option) == value);
            if let Some(option) = found {
                document.set_attribute_html(option, "selected", "");
            }
        });
    });
    Ok(())
}

pub fn get_selected(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<bool, Thrown> {
    Ok(cx.read(|_, document| match select_of(document, this) {
        Some(select) if !document.has_attribute(select, "multiple") => {
            chosen(document, select) == Some(this)
        }
        _ => document.has_attribute(this, "selected"),
    }))
}

pub fn set_selected(cx: &mut Cx<'_, '_, '_>, this: NodeKey, value: bool) -> Result<(), Thrown> {
    if value {
        cx.change(|document| {
            if let Some(select) = select_of(document, this)
                && !document.has_attribute(select, "multiple")
            {
                document.quietly(|document| unmark(document, select));
            }
        });
    }
    write_boolean(cx, this, Reflected::Bool("selected"), value)
}

/// What a browser labels an access key with: the key itself here.
pub fn get_access_key_label(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    text(cx, this, Reflected::Text("accesskey"))
}

fn unsigned(cx: &mut Cx<'_, '_, '_>, this: NodeKey, of: Reflected) -> Result<u32, Thrown> {
    integer(cx, this, of).map(|value| value.max(0) as u32)
}

fn write_unsigned(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    of: Reflected,
    value: u32,
) -> Result<(), Thrown> {
    write_integer(cx, this, of, value as i32)
}

// ---- The `on*` attributes of `GlobalEventHandlers` ----

macro_rules! handlers {
    ($($get:ident, $set:ident, $kind:literal;)*) => {
        $(
            #[doc = concat!("The `on", $kind, "` handler of the element.")]
            pub fn $get<'s>(cx: &mut Cx<'_, 's, '_>, this: NodeKey) -> Result<Js<'s>, Thrown> {
                crate::native::events::handler(cx, this, $kind)
            }

            #[doc = concat!("Set the `on", $kind, "` handler of the element.")]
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
