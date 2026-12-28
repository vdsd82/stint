//! Storing a Rust-side key in a JavaScript object's internal fields.
//!
//! A wrapper object carries the key of the thing it wraps in two internal
//! fields, as plain integers. Nothing is allocated on the Rust side for the
//! wrapper, so there is nothing whose lifetime has to be managed.

use v8::{Local, PinScope};

/// Internal fields used by [`store`].
pub const FIELD_COUNT: usize = 2;

/// Store `(a, b)`, typically a node index and its generation, in `object`.
/// The object's template must reserve [`FIELD_COUNT`] internal fields.
pub fn store(object: Local<'_, v8::Object>, scope: &PinScope<'_, '_, ()>, a: u32, b: u32) -> bool {
    let first = object.set_internal_field(0, v8::Integer::new_from_unsigned(scope, a).cast());
    let second = object.set_internal_field(1, v8::Integer::new_from_unsigned(scope, b).cast());
    first && second
}

/// Read a key stored by [`store`]. `None` when the object is not a wrapper.
pub fn load(object: Local<'_, v8::Object>, scope: &PinScope<'_, '_>) -> Option<(u32, u32)> {
    if object.internal_field_count() < FIELD_COUNT {
        return None;
    }
    let a = object.get_internal_field(scope, 0)?.cast::<v8::Value>();
    let b = object.get_internal_field(scope, 1)?.cast::<v8::Value>();
    Some((a.uint32_value(scope)?, b.uint32_value(scope)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{Engine, EngineOptions};

    #[test]
    fn a_key_round_trips_through_the_internal_fields() {
        let mut engine = Engine::new(&EngineOptions::default());
        let context = engine.create_context(None);
        engine.with_context(&context, |scope| {
            let template = v8::ObjectTemplate::new(scope);
            template.set_internal_field_count(FIELD_COUNT);
            let object = template.new_instance(scope).unwrap();
            assert!(store(object, scope, 4_000_000_000, 7));
            assert_eq!(load(object, scope), Some((4_000_000_000, 7)));
        });
    }

    #[test]
    fn plain_objects_are_not_wrappers() {
        let mut engine = Engine::new(&EngineOptions::default());
        let context = engine.create_context(None);
        engine.with_context(&context, |scope| {
            let object = v8::Object::new(scope);
            assert_eq!(load(object, scope), None);
        });
    }
}
