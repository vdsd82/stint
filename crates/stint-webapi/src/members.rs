//! What only the elements of some tags have: a form's `action`, a table's
//! `rows`. Every element shares one prototype here, so each of these asks
//! which element it is on. What they do is in `controls.js`, which few pages
//! need, so it is run when one of these is first used. Some stand before a
//! native member of the same name, which the other elements still have and
//! `controls.js` builds on.

use std::sync::OnceLock;

use v8::{FunctionTemplate, Local, PinScope, PropertyAttribute, Value};

use crate::builder::Templates;
use crate::interop::{self, Args, Rv};
use crate::world::Interface;

/// A tag or more, or `*` for all, then their members. A method ends in `()`,
/// and what is only written differently in `=`.
const TABLE: [(&str, &str); 80] = [
    ("*", "focus() blur() click()"),
    ("input li meter output progress select textarea", "value"),
    ("input", "checked="),
    ("option", "selected="),
    ("meter progress", "max"),
    ("meter", "min"),
    ("canvas embed iframe img video", "width height"),
    ("details dialog", "open"),
    (
        "dialog",
        "returnValue show() showModal() close() requestClose()",
    ),
    (
        "button fieldset input object output select textarea",
        "form",
    ),
    ("input", "files"),
    ("datalist select", "options"),
    ("select", "selectedOptions selectedIndex"),
    ("option", "index"),
    ("a option script title", "text"),
    (
        "form",
        "method action acceptCharset enctype encoding elements reset() submit() requestSubmit()",
    ),
    ("form select", "length"),
    (
        "button input",
        "formAction formMethod formEnctype formTarget formNoValidate",
    ),
    (
        "input",
        "defaultChecked list valueAsNumber valueAsDate stepUp() stepDown() indeterminate accept",
    ),
    ("option", "defaultSelected"),
    ("input output textarea", "defaultValue"),
    ("select", "add() item() namedItem()"),
    ("label", "control"),
    (
        "button input meter output progress select textarea",
        "labels",
    ),
    (
        "button fieldset input object output select textarea",
        "validity willValidate validationMessage setCustomValidity()",
    ),
    (
        "button fieldset form input object output select textarea",
        "checkValidity() reportValidity()",
    ),
    (
        "input textarea",
        "setSelectionRange() select() setRangeText() selectionStart selectionEnd selectionDirection minLength",
    ),
    ("textarea", "textLength cols"),
    ("input select", "size"),
    ("progress", "position"),
    ("meter", "low high optimum"),
    ("table tbody textarea tfoot thead", "rows"),
    ("table tbody tfoot thead", "insertRow() deleteRow()"),
    (
        "table",
        "tBodies caption tHead tFoot createCaption() deleteCaption() createTHead() deleteTHead()",
    ),
    ("table", "createTFoot() deleteTFoot() createTBody()"),
    (
        "tr",
        "cells rowIndex sectionRowIndex insertCell() deleteCell()",
    ),
    ("td th", "cellIndex scope abbr headers"),
    ("img source", "srcset"),
    ("img", "decoding complete decode()"),
    ("audio img video", "currentSrc"),
    ("iframe", "srcdoc allow sandbox"),
    ("meta", "httpEquiv"),
    ("link", "as"),
    ("a area form link", "relList"),
    ("del ins time", "dateTime"),
    ("blockquote del ins q", "cite"),
    ("script", "noModule"),
    ("track", "default track"),
    (
        "audio video",
        "paused ended seeking duration readyState networkState error currentTime volume",
    ),
    ("audio video", "playbackRate defaultPlaybackRate textTracks"),
    ("audio video", "canPlayType() play() pause() load()"),
    ("slot", "assignedNodes() assignedElements()"),
    (
        "audio video",
        "HAVE_NOTHING HAVE_METADATA HAVE_CURRENT_DATA HAVE_FUTURE_DATA HAVE_ENOUGH_DATA",
    ),
    (
        "audio video",
        "NETWORK_EMPTY NETWORK_IDLE NETWORK_LOADING NETWORK_NO_SOURCE",
    ),
    (
        "audio video",
        "buffered played seekable defaultMuted addTextTrack()",
    ),
    (
        "video",
        "videoWidth videoHeight disablePictureInPicture requestPictureInPicture()",
    ),
    ("img", "naturalWidth naturalHeight isMap"),
    ("link style", "sheet"),
    (
        "caption col colgroup div embed h1 h2 h3 h4 h5 h6 hr iframe img input legend object p table tbody td tfoot th thead tr",
        "align",
    ),
    ("img object table", "border"),
    ("table", "cellPadding cellSpacing frame rules summary"),
    ("body table td th tr", "bgColor"),
    ("col colgroup tbody td tfoot th thead tr", "vAlign"),
    ("td th", "noWrap axis"),
    ("body", "text link vLink aLink background"),
    ("font", "face size color"),
    ("hr", "size color noShade"),
    ("br", "clear"),
    ("dir dl menu ol ul", "compact"),
    ("a area", "ping coords shape"),
    ("a link", "hreflang rev charset"),
    ("meta script", "charset"),
    (
        "frame iframe",
        "frameBorder scrolling marginWidth marginHeight",
    ),
    ("frame iframe img", "longDesc"),
    ("iframe", "allowFullscreen"),
    ("iframe img link script", "fetchPriority"),
    ("object", "data"),
    ("input textarea", "dirName"),
    ("input", "capture"),
    ("link", "imageSrcset imageSizes"),
];

/// One line of the table, taken apart.
struct Member {
    tags: Vec<&'static str>,
    name: &'static str,
    method: bool,
    /// It is read as the native one is.
    written: bool,
}

fn members() -> &'static [Member] {
    static MEMBERS: OnceLock<Vec<Member>> = OnceLock::new();
    MEMBERS.get_or_init(|| {
        let mut members: Vec<Member> = Vec::new();
        for member in TABLE.iter().flat_map(|(tags, names)| {
            names.split(' ').map(|name| Member {
                tags: tags.split(' ').collect(),
                name: name.trim_end_matches(['(', ')', '=']),
                method: name.ends_with("()"),
                written: name.ends_with('='),
            })
        }) {
            // One name may be in more than one line.
            match members.iter_mut().find(|other| other.name == member.name) {
                Some(other) => other.tags.extend(member.tags),
                None => members.push(member),
            }
        }
        members
    })
}

/// The names of them all.
pub fn names() -> impl Iterator<Item = &'static str> {
    members().iter().map(|member| member.name)
}

/// Put them on the elements' prototype, before any template is a function.
pub(crate) fn install(scope: &PinScope<'_, '_, ()>, templates: &Templates<'_>) {
    let prototype = templates.prototype(scope, Interface::HtmlElement);
    let kept = templates.kept();
    for (index, member) in members().iter().enumerate() {
        let data = v8::Integer::new_from_unsigned(scope, index as u32);
        let native = kept.iter().find(|kept| kept.name == member.name);
        let name = interop::name(scope, member.name);
        if member.method && native.is_some() {
            let function = FunctionTemplate::builder(interop::called(call))
                .data(data.cast())
                .build(scope);
            function.set_class_name(interop::text(scope, member.name));
            prototype.set(name, function.cast());
            continue;
        }
        let get = match native {
            Some(native) if member.written => Local::new(scope, &native.get),
            _ => {
                let get = FunctionTemplate::builder(interop::called(get))
                    .data(data.cast())
                    .build(scope);
                get.set_class_name(interop::text(scope, &format!("get {}", member.name)));
                get
            }
        };
        let set = FunctionTemplate::builder(interop::called(set))
            .data(data.cast())
            .length(1)
            .build(scope);
        set.set_class_name(interop::text(scope, &format!("set {}", member.name)));
        prototype.set_accessor_property(name, Some(get), Some(set), PropertyAttribute::NONE);
    }
}

/// The member an accessor is for, and whether the element it was called on
/// has it. `None` for what is not an element.
fn asked(scope: &PinScope<'_, '_>, args: &Args<'_>) -> (&'static Member, Option<bool>) {
    let index = args.data().cast::<v8::Integer>().value() as usize;
    let member = &members()[index];
    let has = interop::node_of(scope, args.this()).and_then(|key| {
        interop::world(scope).with_document(|document| {
            let tag = &*document.element(key)?.name.local;
            Some(member.tags.contains(&tag) || member.tags == ["*"])
        })
    });
    (member, has)
}

/// The native member of that name: a method or what reads an attribute, or
/// what writes it.
fn native<'s>(
    scope: &PinScope<'s, '_>,
    name: &str,
    written: bool,
) -> Option<Local<'s, v8::Function>> {
    let template = {
        let world = interop::world(scope);
        let (get, set) = world.kept.get(name)?;
        let template = if written { set.as_ref()? } else { get };
        Local::new(scope, template)
    };
    template.get_function(scope)
}

/// Have the native member do it, whose answer or refusal is ours.
fn natively<'s>(
    scope: &mut PinScope<'s, '_>,
    function: Local<'s, v8::Function>,
    args: &Args<'s>,
    rv: &mut Rv<'s>,
) {
    let passed: Vec<_> = (0..args.length()).map(|index| args.get(index)).collect();
    if let Some(value) = function.call(scope, args.this().cast(), &passed) {
        rv.set(value);
    }
}

/// For `members.js`: the native members, by name, each as what defines a
/// property.
pub(crate) fn natives<'s>(scope: &mut PinScope<'s, '_>, _args: Args<'s>, mut rv: Rv<'s>) {
    let names: Vec<_> = interop::world(scope).kept.keys().copied().collect();
    let all = v8::Object::new(scope);
    for name in names {
        let described = v8::Object::new(scope);
        let get = native(scope, name, false);
        let set = native(scope, name, true);
        let parts = match set {
            Some(_) => [("get", get), ("set", set)],
            None => [("value", get), ("set", None)],
        };
        for (part, function) in parts {
            if let Some(function) = function {
                described.set(scope, interop::name(scope, part).cast(), function.cast());
            }
        }
        all.set(scope, interop::name(scope, name).cast(), described.cast());
    }
    rv.set(all.cast());
}

/// A method that stands before a native one.
fn call<'s>(scope: &mut PinScope<'s, '_>, args: Args<'s>, mut rv: Rv<'s>) {
    let (member, has) = asked(scope, &args);
    let function = if has == Some(true) {
        let name = interop::string(scope, member.name);
        pass(scope, "get", &[args.this().cast(), name])
            .and_then(|function| function.try_cast::<v8::Function>().ok())
    } else {
        native(scope, member.name, false)
    };
    if let Some(function) = function {
        natively(scope, function, &args, &mut rv);
    }
}

/// Have `controls.js` read or write it. What that throws is the answer.
fn pass<'s>(
    scope: &mut PinScope<'s, '_>,
    hook: &str,
    args: &[Local<'s, Value>],
) -> Option<Local<'s, Value>> {
    let hook = crate::hooks::hook(scope, hook)?;
    hook.call(scope, interop::undefined(scope), args)
}

fn get<'s>(scope: &mut PinScope<'s, '_>, args: Args<'s>, mut rv: Rv<'s>) {
    let (member, has) = asked(scope, &args);
    if has != Some(true)
        && let Some(function) = native(scope, member.name, false)
    {
        return natively(scope, function, &args, &mut rv);
    }
    match has {
        // Where it does not apply there is none, as pages tell a list from
        // an element by its `item`.
        Some(false) => {}
        None if !member.method => {
            interop::illegal(scope);
        }
        // A method can be asked for on the prototype, to see that it is there.
        _ => {
            let name = interop::string(scope, member.name);
            if let Some(value) = pass(scope, "get", &[args.this().cast(), name]) {
                rv.set(value);
            }
        }
    }
}

fn set<'s>(scope: &mut PinScope<'s, '_>, args: Args<'s>, mut rv: Rv<'s>) {
    let (member, has) = asked(scope, &args);
    if has != Some(true)
        && let Some(function) = native(scope, member.name, true)
    {
        return natively(scope, function, &args, &mut rv);
    }
    match has {
        None if !member.method => {
            interop::illegal(scope);
        }
        Some(true) if !member.method => {
            let name = interop::string(scope, member.name);
            pass(scope, "set", &[args.this().cast(), name, args.get(0)]);
        }
        // On any other element it is an ordinary one a page may use.
        _ => {
            let name = interop::name(scope, member.name);
            args.this()
                .define_own_property(scope, name, args.get(0), PropertyAttribute::NONE);
        }
    }
}
