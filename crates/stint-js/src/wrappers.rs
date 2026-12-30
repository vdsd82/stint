//! The wrapper table: one JavaScript object per Rust-side key, for as long
//! as JavaScript is holding it.
//!
//! The table owns nothing. Each entry is a weak handle, and the only thing a
//! finalizer does is drop the entry. The wrapped thing lives in Rust (a
//! document owns its nodes); JavaScript only ever borrows it.

use rustc_hash::FxHashMap as HashMap;
use std::hash::Hash;

use v8::{Local, PinScope};

/// Keys a wrapper table can be keyed by.
pub trait WrapperKey: Copy + Eq + Hash + 'static {}

impl<T: Copy + Eq + Hash + 'static> WrapperKey for T {}

/// One entry per live wrapper.
pub struct WrapperTable<K> {
    entries: HashMap<K, v8::Weak<v8::Object>>,
}

/// How to drop each table of an isolate.
struct Tables(Vec<fn(&mut v8::Isolate)>);

/// Drop the tables of an isolate that is about to go. V8 collects once more
/// as it goes, and tells every weak handle it still knows; one that outlives
/// this can no longer take itself off that list.
pub(crate) fn drop_tables(isolate: &mut v8::Isolate) {
    for forget in isolate
        .remove_slot::<Tables>()
        .map_or_else(Vec::new, |tables| tables.0)
    {
        forget(isolate);
    }
}

impl<K> Default for WrapperTable<K> {
    fn default() -> Self {
        Self {
            entries: HashMap::default(),
        }
    }
}

impl<K> std::fmt::Debug for WrapperTable<K> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WrapperTable")
            .field("entries", &self.entries.len())
            .finish()
    }
}

impl<K: WrapperKey> WrapperTable<K> {
    /// Install an empty table on the isolate behind `scope`. Call once per
    /// isolate, before any wrapper is made.
    pub fn install(scope: &mut PinScope<'_, '_, ()>) {
        scope.set_slot(Self::default());
        let forget: fn(&mut v8::Isolate) = |isolate| {
            isolate.remove_slot::<Self>();
        };
        if let Some(tables) = scope.get_slot_mut::<Tables>() {
            tables.0.push(forget);
        } else {
            scope.set_slot(Tables(vec![forget]));
        }
    }

    /// The JavaScript object for `key`, if JavaScript still holds one.
    pub fn get<'s>(scope: &mut PinScope<'s, '_, ()>, key: K) -> Option<Local<'s, v8::Object>> {
        let table = scope.get_slot_mut::<Self>()?;
        let weak = table.entries.get(&key)?.clone();
        weak.to_local(scope)
    }

    /// Number of entries whose object has not been collected yet.
    pub fn len(scope: &mut PinScope<'_, '_, ()>) -> usize {
        scope
            .get_slot::<Self>()
            .map_or(0, |table| table.entries.len())
    }

    /// Remember `object` as the wrapper for `key`. When JavaScript drops the
    /// object, the entry disappears on its own.
    pub fn track(scope: &mut PinScope<'_, '_, ()>, key: K, object: Local<'_, v8::Object>) {
        let weak = v8::Weak::with_finalizer(
            scope.as_mut(),
            object,
            Box::new(move |isolate| {
                if let Some(table) = isolate.get_slot_mut::<Self>() {
                    table.entries.remove(&key);
                }
            }),
        );
        if let Some(table) = scope.get_slot_mut::<Self>() {
            table.entries.insert(key, weak);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::Context;
    use crate::engine::{Engine, EngineOptions};

    type Key = (u32, u32);

    fn setup() -> (Engine, Context) {
        let mut engine = Engine::new(&EngineOptions::default());
        engine.with(WrapperTable::<Key>::install);
        let context = engine.create_context(None);
        (engine, context)
    }

    /// Make a wrapper for `key`, reusing a live one when there is one.
    fn wrap<'s>(scope: &mut PinScope<'s, '_>, key: Key) -> Local<'s, v8::Object> {
        if let Some(object) = WrapperTable::<Key>::get(scope, key) {
            return object;
        }
        let object = v8::Object::new(scope);
        WrapperTable::<Key>::track(scope, key, object);
        object
    }

    #[test]
    fn the_same_key_gives_the_same_object() {
        let (mut engine, context) = setup();
        engine.with_context(&context, |scope| {
            let first = wrap(scope, (1, 1));
            let second = wrap(scope, (1, 1));
            assert!(first.strict_equals(second.cast()));
            let other = wrap(scope, (2, 1));
            assert!(!first.strict_equals(other.cast()));
            assert_eq!(WrapperTable::<Key>::len(scope), 2);
        });
    }

    #[test]
    fn an_engine_that_goes_drops_its_tables_first() {
        let (mut engine, context) = setup();
        engine.with_context(&context, |scope| {
            let _ = wrap(scope, (1, 1));
            assert_eq!(WrapperTable::<Key>::len(scope), 1);
            drop_tables(scope);
            assert!(scope.get_slot::<WrapperTable<Key>>().is_none());
        });
    }

    #[test]
    fn a_dropped_wrapper_leaves_the_table() {
        let (mut engine, context) = setup();
        // Handles created in a scope root their objects until it closes, so
        // each wrapper is made in a scope of its own.
        let kept = {
            let mut kept = None;
            engine.with_context(&context, |scope| {
                let held = wrap(scope, (7, 3));
                kept = Some(v8::Global::new(scope.as_ref(), held));
            });
            kept.expect("global")
        };
        engine.with_context(&context, |scope| {
            let _ = wrap(scope, (8, 3));
        });
        engine.with_context(&context, |scope| {
            // A full collection runs the finalizers.
            scope.low_memory_notification();
            assert!(
                WrapperTable::<Key>::get(scope, (7, 3)).is_some(),
                "still referenced"
            );
            assert!(
                WrapperTable::<Key>::get(scope, (8, 3)).is_none(),
                "collected"
            );
            assert_eq!(
                WrapperTable::<Key>::len(scope),
                1,
                "its entry was finalized"
            );
        });
        drop(kept);
    }
}
