//! Getting JavaScript values into Rust and back.

use v8::{Local, PinScope};

/// An owned description of a JavaScript value, safe to keep after the scope
/// that produced it is gone.
#[derive(Clone, Debug, PartialEq)]
pub enum JsValue {
    Undefined,
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    /// Big integers keep their decimal text: they do not fit in `f64`.
    BigInt(String),
    /// A symbol's description.
    Symbol(String),
    /// A function's name, or empty for anonymous ones.
    Function(String),
    Object(ObjectKind),
}

/// What kind of object a value is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ObjectKind {
    Object,
    Array(usize),
    Date,
    RegExp,
    Promise,
    Map,
    Set,
    Error,
    Other(String),
}

impl JsValue {
    /// Describe `value`. Needs a context, since it may run conversion code.
    pub fn from_v8(scope: &mut PinScope<'_, '_>, value: Local<'_, v8::Value>) -> Self {
        if value.is_undefined() {
            Self::Undefined
        } else if value.is_null() {
            Self::Null
        } else if value.is_boolean() {
            Self::Bool(value.boolean_value(scope))
        } else if value.is_number() {
            Self::Number(value.number_value(scope).unwrap_or(f64::NAN))
        } else if value.is_string() {
            Self::String(value.to_rust_string_lossy(scope))
        } else if value.is_big_int() {
            Self::BigInt(text_of(scope, value).trim_end_matches('n').to_owned())
        } else if value.is_symbol() {
            // `toString` throws on a symbol; the description is the text.
            let symbol: Local<'_, v8::Symbol> = value.cast();
            let description = symbol.description(scope);
            Self::Symbol(if description.is_string() {
                description.to_rust_string_lossy(scope)
            } else {
                String::new()
            })
        } else if value.is_function() {
            let function: Local<'_, v8::Function> = value.cast();
            Self::Function(function.get_name(scope).to_rust_string_lossy(scope))
        } else if value.is_promise() {
            Self::Object(ObjectKind::Promise)
        } else if value.is_native_error() {
            Self::Object(ObjectKind::Error)
        } else if value.is_array() {
            let array: Local<'_, v8::Array> = value.cast();
            Self::Object(ObjectKind::Array(array.length() as usize))
        } else if let Some(object) = value.to_object(scope) {
            let kind = match object
                .get_constructor_name()
                .to_rust_string_lossy(scope)
                .as_str()
            {
                "Object" => ObjectKind::Object,
                "Date" => ObjectKind::Date,
                "RegExp" => ObjectKind::RegExp,
                "Map" => ObjectKind::Map,
                "Set" => ObjectKind::Set,
                other => ObjectKind::Other(other.to_owned()),
            };
            Self::Object(kind)
        } else {
            Self::Undefined
        }
    }

    /// Create the matching JavaScript value. Objects, functions, symbols and
    /// big integers become `undefined`; they only exist inside a context.
    pub fn to_v8<'s>(&self, scope: &PinScope<'s, '_, ()>) -> Local<'s, v8::Value> {
        match self {
            Self::Undefined => v8::undefined(scope).cast(),
            Self::Null => v8::null(scope).cast(),
            Self::Bool(value) => v8::Boolean::new(scope, *value).cast(),
            Self::Number(value) => v8::Number::new(scope, *value).cast(),
            Self::String(value) => js_string(scope, value).cast(),
            Self::BigInt(_) | Self::Symbol(_) | Self::Function(_) | Self::Object(_) => {
                v8::undefined(scope).cast()
            }
        }
    }
}

fn text_of(scope: &mut PinScope<'_, '_>, value: Local<'_, v8::Value>) -> String {
    value
        .to_string(scope)
        .map_or_else(String::new, |text| text.to_rust_string_lossy(scope))
}

/// Build a JavaScript string.
pub fn js_string<'s>(scope: &PinScope<'s, '_, ()>, text: &str) -> Local<'s, v8::String> {
    v8::String::new(scope, text).expect("out of memory")
}

/// Read a JavaScript string, or `None` for anything else.
pub fn as_rust_string(scope: &mut PinScope<'_, '_>, value: Local<'_, v8::Value>) -> Option<String> {
    value.is_string().then(|| value.to_rust_string_lossy(scope))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{Engine, EngineOptions};

    fn eval(source: &str) -> JsValue {
        let mut engine = Engine::new(&EngineOptions::default());
        let context = engine.create_context(None);
        context
            .eval(&mut engine, source, "test.js")
            .expect("no exception")
    }

    #[test]
    fn primitives_come_back_as_they_went() {
        assert_eq!(eval("undefined"), JsValue::Undefined);
        assert_eq!(eval("null"), JsValue::Null);
        assert_eq!(eval("true"), JsValue::Bool(true));
        assert_eq!(eval("1.5"), JsValue::Number(1.5));
        assert_eq!(eval("'héllo'"), JsValue::String("héllo".to_owned()));
        assert_eq!(
            eval("10n ** 20n"),
            JsValue::BigInt("100000000000000000000".to_owned())
        );
        assert_eq!(eval("Symbol('tag')"), JsValue::Symbol("tag".to_owned()));
        assert_eq!(eval("Symbol()"), JsValue::Symbol(String::new()));
    }

    #[test]
    fn objects_are_described_by_kind() {
        assert_eq!(eval("({})"), JsValue::Object(ObjectKind::Object));
        assert_eq!(eval("[1, 2, 3]"), JsValue::Object(ObjectKind::Array(3)));
        assert_eq!(eval("[]"), JsValue::Object(ObjectKind::Array(0)));
        assert_eq!(eval("new Date(0)"), JsValue::Object(ObjectKind::Date));
        assert_eq!(eval("new Error('x')"), JsValue::Object(ObjectKind::Error));
        assert_eq!(
            eval("Promise.resolve(1)"),
            JsValue::Object(ObjectKind::Promise)
        );
        assert_eq!(eval("(function () {})"), JsValue::Function(String::new()));
        assert_eq!(
            eval("(function foo() {})"),
            JsValue::Function("foo".to_owned())
        );
    }

    #[test]
    fn values_survive_the_round_trip() {
        let values = [
            JsValue::Undefined,
            JsValue::Null,
            JsValue::Bool(false),
            JsValue::Number(-2.5),
            JsValue::String("s".to_owned()),
        ];
        for value in values {
            let mut engine = Engine::new(&EngineOptions::default());
            let context = engine.create_context(None);
            engine.with_context(&context, |scope| {
                let back = JsValue::from_v8(scope, value.to_v8(scope));
                assert_eq!(back, value);
            });
        }
    }
}
