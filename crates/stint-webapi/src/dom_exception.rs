//! `DOMException`: the error the DOM throws, which is an `Error` with a
//! name of its own.
//!
//! It is bound by hand rather than generated: a thrown value has to be one
//! V8 sees as an error, with a stack and `Error` behind it, which the
//! generator's platform objects are not. Everything else about it is as a
//! browser's: `name`, `message` and `code` are its own properties, the
//! legacy codes are constants, and `DOMException.prototype` comes after
//! `Error.prototype`.

use v8::{
    FunctionCallbackArguments, FunctionTemplate, Local, PinScope, PropertyAttribute, ReturnValue,
    Value,
};

use crate::builder::Templates;
use crate::interop::{self, Thrown};
use crate::world::Interface;

/// Each name a `DOMException` has, the constant its legacy `code` is,
/// and the code.
const NAMES: &[(&str, &str, u16)] = &[
    ("IndexSizeError", "INDEX_SIZE_ERR", 1),
    ("DOMStringSizeError", "DOMSTRING_SIZE_ERR", 2),
    ("HierarchyRequestError", "HIERARCHY_REQUEST_ERR", 3),
    ("WrongDocumentError", "WRONG_DOCUMENT_ERR", 4),
    ("InvalidCharacterError", "INVALID_CHARACTER_ERR", 5),
    ("NoDataAllowedError", "NO_DATA_ALLOWED_ERR", 6),
    (
        "NoModificationAllowedError",
        "NO_MODIFICATION_ALLOWED_ERR",
        7,
    ),
    ("NotFoundError", "NOT_FOUND_ERR", 8),
    ("NotSupportedError", "NOT_SUPPORTED_ERR", 9),
    ("InUseAttributeError", "INUSE_ATTRIBUTE_ERR", 10),
    ("InvalidStateError", "INVALID_STATE_ERR", 11),
    ("SyntaxError", "SYNTAX_ERR", 12),
    ("InvalidModificationError", "INVALID_MODIFICATION_ERR", 13),
    ("NamespaceError", "NAMESPACE_ERR", 14),
    ("InvalidAccessError", "INVALID_ACCESS_ERR", 15),
    ("ValidationError", "VALIDATION_ERR", 16),
    ("TypeMismatchError", "TYPE_MISMATCH_ERR", 17),
    ("SecurityError", "SECURITY_ERR", 18),
    ("NetworkError", "NETWORK_ERR", 19),
    ("AbortError", "ABORT_ERR", 20),
    ("URLMismatchError", "URL_MISMATCH_ERR", 21),
    ("QuotaExceededError", "QUOTA_EXCEEDED_ERR", 22),
    ("TimeoutError", "TIMEOUT_ERR", 23),
    ("InvalidNodeTypeError", "INVALID_NODE_TYPE_ERR", 24),
    ("DataCloneError", "DATA_CLONE_ERR", 25),
];

/// The constructor `new DOMException(message = "", name = "Error")`.
pub fn constructor_template<'s>(scope: &PinScope<'s, '_, ()>) -> Local<'s, FunctionTemplate> {
    v8::FunctionTemplate::builder(construct)
        .length(0)
        .build(scope)
}

fn construct<'s, 'i>(
    scope: &mut PinScope<'s, 'i>,
    args: FunctionCallbackArguments<'_>,
    mut rv: ReturnValue<'s, Value>,
) {
    if !args.is_construct_call() {
        interop::throw(
            scope,
            "Failed to construct 'DOMException': Please use the 'new' operator, this DOM object constructor cannot be called as a function.",
        );
        return;
    }
    let message = text_of(scope, args.get(0), "");
    let name = text_of(scope, args.get(1), "Error");
    rv.set(make(scope, &name, &message).cast());
}

/// The argument as a string, or `missing` when it was left out.
fn text_of(scope: &PinScope<'_, '_>, value: Local<'_, Value>, missing: &str) -> String {
    if value.is_undefined() {
        return missing.to_owned();
    }
    value.to_string(scope).map_or_else(
        || missing.to_owned(),
        |text| text.to_rust_string_lossy(scope),
    )
}

/// An error of the name `name`: what the DOM throws, and what the
/// constructor makes.
pub fn make<'s>(scope: &PinScope<'s, '_>, name: &str, message: &str) -> Local<'s, v8::Object> {
    let text = v8::String::new(scope, message).expect("out of memory");
    let error = v8::Exception::error(scope, text)
        .to_object(scope)
        .expect("an error is an object");
    let prototype = interop::world(scope)
        .interfaces()
        .map(|set| set.prototype(Interface::DomException));
    if let Some(prototype) = prototype {
        let _ = error.set_prototype(scope, interop::local(scope, &prototype).cast());
    }
    let code = NAMES
        .iter()
        .find(|(known, _, _)| *known == name)
        .map_or(0, |(_, _, code)| *code);
    define(scope, error, "name", interop::string(scope, name));
    define(scope, error, "message", interop::string(scope, message));
    define(
        scope,
        error,
        "code",
        interop::number(scope, f64::from(code)),
    );
    error
}

/// A property a script can change but `Object.keys` does not list, as an
/// `Error`'s own are.
fn define<'s>(
    scope: &PinScope<'s, '_>,
    object: Local<'s, v8::Object>,
    name: &str,
    value: Local<'s, Value>,
) {
    let _ = object.define_own_property(
        scope,
        interop::name(scope, name),
        value,
        PropertyAttribute::DONT_ENUM,
    );
}

/// The codes, which are constants. Before any template is a function.
pub fn install(scope: &PinScope<'_, '_, ()>, templates: &Templates<'_>) {
    let interface = templates.get(Interface::DomException);
    for (_, constant, code) in NAMES {
        crate::glue::constant(scope, interface, constant, i64::from(*code));
    }
}

/// Once every template is a function: `DOMException.prototype` comes after
/// `Error.prototype`.
pub fn publish(scope: &PinScope<'_, '_>) {
    let Some(prototype) = interop::world(scope)
        .interfaces()
        .map(|set| set.prototype(Interface::DomException))
    else {
        return;
    };
    let prototype = interop::local(scope, &prototype);
    let error = interop::window(scope)
        .get(scope, interop::name(scope, "Error").cast())
        .and_then(|error| error.to_object(scope))
        .and_then(|error| error.get(scope, interop::name(scope, "prototype").cast()))
        .and_then(|prototype| prototype.to_object(scope));
    if let Some(error) = error {
        let _ = prototype.set_prototype(scope, error.cast());
    }
}

/// Throw the `DOMException` a DOM failure is, in a native function.
pub fn throw(scope: &PinScope<'_, '_>, name: &str, message: impl AsRef<str>) -> Thrown {
    let exception = make(scope, name, message.as_ref());
    scope.throw_exception(exception.cast());
    Thrown
}
