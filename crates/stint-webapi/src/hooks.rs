//! What the native side asks of `members.js` and `observers.js`: to report an error or a
//! rejection to the page, to find a form's fields, and to say that a link
//! has loaded. Each is a function the script hands over when it is
//! installed; a worker has none.

use stint_js::JsError;
use v8::{Global, Local, Object, PinScope, Value};

use crate::interop;
use crate::world::{Level, Target};

/// Keep the functions a bundled script answers with, each by its name.
pub(crate) fn keep(scope: &PinScope<'_, '_>, made: Local<'_, Value>) {
    let Some(made) = interop::object_of(scope, made) else {
        return;
    };
    for name in [
        "report", "rejected", "field", "item", "linked", "get", "set", "pause", "resume",
        "deliver", "react", "make", "scope",
    ] {
        if let Some(hook) = made
            .get(scope, interop::name(scope, name).cast())
            .filter(|hook| hook.is_function())
            .and_then(|hook| hook.to_object(scope))
        {
            interop::world_mut(scope).set_object(&key(name), Global::new(scope, hook));
        }
    }
}

fn key(name: &str) -> String {
    format!("hook {name}")
}

/// One of the functions.
pub(crate) fn hook<'s>(scope: &PinScope<'s, '_>, name: &str) -> Option<Local<'s, v8::Function>> {
    let hook = interop::world(scope).object(&key(name))?;
    Some(interop::local(scope, &hook).cast())
}

/// Call one of the functions. `None` when there is none, or it threw.
pub(crate) fn call<'s>(
    scope: &mut PinScope<'s, '_>,
    name: &str,
    args: &[Local<'s, Value>],
) -> Option<Local<'s, Value>> {
    let hook = hook(scope, name)?;
    v8::tc_scope!(let tc, scope);
    let undefined = interop::undefined(tc);
    hook.call(tc, undefined, args)
}

/// Have the observers hear of what was noted, once the script is done.
pub(crate) fn observed(scope: &mut PinScope<'_, '_>) {
    if let Some(deliver) = hook(scope, "deliver") {
        scope.enqueue_microtask(deliver);
    }
}

/// Tell custom elements which of their attributes changed.
pub(crate) fn react(scope: &mut PinScope<'_, '_>, changes: Vec<stint_dom::AttributeChange>) {
    for change in changes {
        let now = interop::world(scope).with_document(|document| {
            document
                .attributes(change.element)
                .iter()
                .find(|attribute| {
                    *attribute.name.local == *change.local
                        && *attribute.name.ns == *change.namespace
                })
                .map(|attribute| attribute.value.to_string())
        });
        let Some(mut args) = described(scope, &change) else {
            continue;
        };
        args.push(match now {
            Some(now) => interop::string(scope, &now),
            None => interop::null(scope),
        });
        call(scope, "react", &args);
    }
}

/// The element, the attribute's name, its namespace and what it was.
fn described<'s>(
    scope: &mut PinScope<'s, '_>,
    change: &stint_dom::AttributeChange,
) -> Option<Vec<Local<'s, Value>>> {
    let element = interop::wrap_node(scope, change.element)?;
    let namespace = Some(&change.namespace).filter(|namespace| !namespace.is_empty());
    let text = |text: Option<&String>| {
        text.map_or_else(|| interop::null(scope), |text| interop::string(scope, text))
    };
    Some(vec![
        element.cast(),
        interop::string(scope, &change.local),
        text(namespace),
        text(change.old.as_ref()),
    ])
}

/// For `observers.js`: with an argument, whether to note the changes of
/// attributes; without, those noted, four values to each.
pub(crate) fn attributes<'s>(
    scope: &mut PinScope<'s, '_>,
    args: interop::Args<'s>,
    mut rv: interop::Rv<'s>,
) {
    if args.length() > 0 {
        let on = args.get(0).is_true();
        interop::world_mut(scope).with_document_mut(|document| document.note_attributes(on));
        return;
    }
    let noted = interop::world_mut(scope).with_document_mut(stint_dom::Document::take_noted);
    let values: Vec<_> = noted
        .iter()
        .filter_map(|change| described(scope, change))
        .flatten()
        .collect();
    rv.set(interop::array(scope, values).cast());
}

fn heard(scope: &PinScope<'_, '_>, kind: &str) -> bool {
    !interop::world(scope)
        .listeners_in_order(Target::Window, kind)
        .is_empty()
}

/// Fire `error` at the window for an error no script caught. Whether a
/// listener dealt with it, which keeps it off the console.
pub(crate) fn error<'s>(
    scope: &mut PinScope<'s, '_>,
    text: &str,
    at: Option<&JsError>,
    value: Option<Local<'s, Value>>,
) -> bool {
    if !heard(scope, "error") {
        return false;
    }
    let place = |part: Option<u32>| f64::from(part.unwrap_or(0));
    let resource = at.and_then(|at| at.resource.as_deref()).unwrap_or("");
    let args = [
        interop::string(scope, text),
        interop::string(scope, resource),
        interop::number(scope, place(at.and_then(|at| at.line))),
        interop::number(scope, place(at.and_then(|at| at.column))),
        value.unwrap_or_else(|| interop::null(scope)),
    ];
    call(scope, "report", &args).is_some_and(|handled| handled.is_true())
}

/// Report an error that was caught here only because no script did.
pub(crate) fn uncaught(scope: &mut PinScope<'_, '_>, caught: &JsError) {
    let value = JsError::take_thrown(scope);
    let text = format!("Uncaught {}", caught.describe());
    if !error(scope, &text, Some(caught), value) {
        interop::world_mut(scope).log(Level::Uncaught, text);
    }
}

/// Fire `unhandledrejection` at the window. Whether a listener dealt with it.
pub(crate) fn rejection(
    scope: &mut PinScope<'_, '_>,
    rejection: &stint_js::engine::Rejection,
) -> bool {
    if !heard(scope, "unhandledrejection") {
        return false;
    }
    let reason = rejection
        .reason(scope)
        .unwrap_or_else(|| interop::undefined(scope));
    let args = [rejection.promise(scope).cast(), reason];
    call(scope, "rejected", &args).is_some_and(|handled| handled.is_true())
}

/// `form.user`: the field of that name, before the form's own members, as
/// pages with a field called `name` or `action` expect.
pub(crate) fn field<'s, 'i, 'a, 'r>(
    scope: &mut PinScope<'s, 'i>,
    name: Local<'a, v8::Name>,
    args: v8::PropertyCallbackArguments<'a>,
    rv: v8::ReturnValue<'r, Value>,
) -> v8::Intercepted {
    let text = name.to_rust_string_lossy(scope);
    let asked = {
        let world = interop::world(scope);
        !world.finding_field.get()
            && interop::node_of(scope, args.holder())
                .is_some_and(|form| world.has_field(form, &text))
    };
    if !asked {
        return v8::Intercepted::kNo;
    }
    let name = interop::string(scope, &text);
    found(scope, "field", args.holder(), name, rv)
}

/// `form[0]` and `select[0]`.
pub(crate) fn item<'s, 'i, 'a, 'r>(
    scope: &mut PinScope<'s, 'i>,
    index: u32,
    args: v8::PropertyCallbackArguments<'a>,
    rv: v8::ReturnValue<'r, Value>,
) -> v8::Intercepted {
    let index = interop::number(scope, index.into());
    found(scope, "item", args.holder(), index, rv)
}

fn found<'s>(
    scope: &mut PinScope<'s, '_>,
    hook: &str,
    holder: Local<'_, Object>,
    asked: Local<'s, Value>,
    mut rv: v8::ReturnValue<'_, Value>,
) -> v8::Intercepted {
    let Some(holder) =
        interop::node_of(scope, holder).and_then(|key| interop::wrap_node(scope, key))
    else {
        return v8::Intercepted::kNo;
    };
    let before = interop::world(scope).finding_field.replace(true);
    let answer = call(scope, hook, &[holder.cast(), asked]);
    interop::world(scope).finding_field.set(before);
    match answer {
        Some(value) if value.is_object() => {
            rv.set(value);
            v8::Intercepted::kYes
        }
        _ => v8::Intercepted::kNo,
    }
}

/// The window's or the document's named elements, as an interceptor.
pub(crate) fn named<'s>(
    scope: &mut PinScope<'s, '_>,
    name: &str,
    of_document: bool,
) -> Option<Local<'s, Value>> {
    if name.is_empty() {
        return None;
    }
    if !of_document {
        let frame = {
            let world = interop::world(scope);
            world.frames.children.iter().copied().find(|frame| {
                world.with_document(|document| {
                    document.attribute(frame.element, "name") == Some(name)
                })
            })
        };
        if let Some(frame) = frame {
            return Some(crate::frames::reach(scope, frame.realm).cast());
        }
    }
    let found = interop::world(scope).named_elements(name, of_document);
    match found[..] {
        [] => None,
        [only] => interop::wrap_node(scope, only).map(|element| element.cast()),
        _ => crate::collection::elements(scope, found).map(|elements| elements.cast()),
    }
}

/// `document.login`: the form, image or embed of that name.
pub(crate) fn document_named<'s, 'i, 'a, 'r>(
    scope: &mut PinScope<'s, 'i>,
    name: Local<'a, v8::Name>,
    _args: v8::PropertyCallbackArguments<'a>,
    mut rv: v8::ReturnValue<'r, Value>,
) -> v8::Intercepted {
    if !interop::world(scope).names_elements.get() {
        return v8::Intercepted::kNo;
    }
    let name = name.to_rust_string_lossy(scope);
    match named(scope, &name, true) {
        Some(value) => {
            rv.set(value);
            v8::Intercepted::kYes
        }
        None => v8::Intercepted::kNo,
    }
}

/// Run an inline classic script a script has just put in the document, as
/// a browser does before the insertion returns. Any other kind waits.
pub(crate) fn run_inserted(scope: &mut PinScope<'_, '_>, key: stint_dom::NodeKey) {
    let Some(code) = interop::world_mut(scope).take_inline_script(key) else {
        return;
    };
    let before = interop::world(scope).current_script();
    interop::world_mut(scope).set_current_script(Some(key));
    let paused = call(scope, "pause", &[]);
    {
        v8::tc_scope!(let tc, scope);
        let resource = interop::string(tc, "<inline>");
        let origin = v8::ScriptOrigin::new(
            tc, resource, 0, 0, false, 0, None, false, false, false, None,
        );
        let ran = v8::String::new(tc, &code)
            .and_then(|code| v8::Script::compile(tc, code, Some(&origin)))
            .and_then(|script| script.run(tc));
        if ran.is_none() {
            let error = stint_js::caught!(tc);
            if error.terminated {
                tc.rethrow();
            } else {
                tc.reset();
                uncaught(tc, &error);
            }
        }
    }
    if let Some(paused) = paused {
        call(scope, "resume", &[paused]);
    }
    interop::world_mut(scope).set_current_script(before);
}

/// `window.event`: the event a listener is being run for.
pub(crate) fn current_event<'s, 'i, 'a, 'r>(
    scope: &mut PinScope<'s, 'i>,
    _name: Local<'a, v8::Name>,
    _args: interop::PropArgs<'a>,
    mut rv: v8::ReturnValue<'r, Value>,
) {
    let event = interop::world(scope).current_event();
    match event.and_then(|event| interop::wrap_event(scope, event)) {
        Some(event) => rv.set(event.cast()),
        None => rv.set_undefined(),
    }
}

/// Say that a link a script put in the document has loaded.
pub(crate) fn linked(scope: &mut PinScope<'_, '_>, key: stint_dom::NodeKey) {
    if let Some(element) = interop::wrap_node(scope, key) {
        let _ = call(scope, "linked", &[element.cast()]);
    }
}
