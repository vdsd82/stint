//! What only the elements of some tags have: a form's `action`, a table's
//! `rows`. Every element shares one prototype here, so each of these asks
//! which element it is on. What they do is in `controls.js`, which few pages
//! need, so it is run when one of these is first used. `members.js` has the
//! rest of them, which add to a member that is already there.

use std::sync::OnceLock;

use v8::{FunctionTemplate, Local, PinScope, PropertyAttribute, Value};

use crate::builder::Templates;
use crate::interop::{self, Args, Rv};
use crate::world::Interface;

/// A tag or more, then their members. A method ends in `()`.
const TABLE: [(&str, &str); 37] = [
    (
        "form",
        "action acceptCharset enctype encoding reset() submit() requestSubmit()",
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
];

/// One line of the table, taken apart.
struct Member {
    tags: Vec<&'static str>,
    name: &'static str,
    method: bool,
}

fn members() -> &'static [Member] {
    static MEMBERS: OnceLock<Vec<Member>> = OnceLock::new();
    MEMBERS.get_or_init(|| {
        TABLE
            .iter()
            .flat_map(|(tags, names)| {
                names.split(' ').map(|name| Member {
                    tags: tags.split(' ').collect(),
                    name: name.trim_end_matches("()"),
                    method: name.ends_with("()"),
                })
            })
            .collect()
    })
}

/// The names of them all.
pub fn names() -> impl Iterator<Item = &'static str> {
    members().iter().map(|member| member.name)
}

/// Put them on the elements' prototype, before any template is a function.
pub(crate) fn install(scope: &PinScope<'_, '_, ()>, templates: &Templates<'_>) {
    let prototype = templates.prototype(scope, Interface::HtmlElement);
    for (index, member) in members().iter().enumerate() {
        let data = v8::Integer::new_from_unsigned(scope, index as u32);
        let get = FunctionTemplate::builder(interop::called(get))
            .data(data.cast())
            .build(scope);
        get.set_class_name(interop::text(scope, &format!("get {}", member.name)));
        let set = FunctionTemplate::builder(interop::called(set))
            .data(data.cast())
            .length(1)
            .build(scope);
        set.set_class_name(interop::text(scope, &format!("set {}", member.name)));
        prototype.set_accessor_property(
            interop::name(scope, member.name),
            Some(get),
            Some(set),
            PropertyAttribute::DONT_ENUM,
        );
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
            Some(member.tags.contains(&tag))
        })
    });
    (member, has)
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

fn set<'s>(scope: &mut PinScope<'s, '_>, args: Args<'s>, _rv: Rv<'s>) {
    let (member, has) = asked(scope, &args);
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
            let attributes = if member.method {
                PropertyAttribute::DONT_ENUM
            } else {
                PropertyAttribute::NONE
            };
            let name = interop::name(scope, member.name);
            args.this()
                .define_own_property(scope, name, args.get(0), attributes);
        }
    }
}
