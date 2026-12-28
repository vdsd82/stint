//! Accessors as the web has them: declared on each interface's prototype,
//! where scripts can find them with `getOwnPropertyDescriptor`, and
//! answered for every wrapper through a property interceptor on the
//! instance, which is how a native accessor in V8 gets to see its receiver.
//!
//! Each interface declares its accessors in a table the world keeps. Once
//! everything is declared, every table is folded into its children's, so
//! that answering a read is one lookup. The prototype holds a descriptor
//! that goes through the same tables. V8 reports a native accessor on a
//! prototype as a data property rather than as a getter and setter, and
//! asks its getter for the value, so the getter says nothing when there is
//! no wrapper to answer for: a browser would show `get` and `set`, and
//! refuse `Node.prototype.nodeType` with a `TypeError`. Accessors as real
//! functions are for the generated bindings.

use std::collections::HashMap;
use std::sync::Arc;

use v8::{Intercepted, Local, PinScope, ReturnValue, Value};

use crate::builder::Templates;
use crate::interop::{self, PropArgs};
use crate::world::{Interface, World};

/// An accessor's getter, as the tables keep it: what V8 hands a getter.
/// Every lifetime is its own, as in the callbacks scripts reach it through.
pub type Get = Arc<
    dyn for<'s, 'i, 'a, 'r> Fn(
        &mut PinScope<'s, 'i>,
        Local<'a, v8::Name>,
        PropArgs<'a>,
        ReturnValue<'r, Value>,
    ),
>;

/// An accessor's setter, likewise.
pub type Set = Arc<
    dyn for<'s, 'i, 'a> Fn(
        &mut PinScope<'s, 'i>,
        Local<'a, v8::Name>,
        Local<'a, Value>,
        PropArgs<'a>,
    ),
>;

/// One accessor: a getter, and a setter unless it is read-only.
#[derive(Clone)]
pub struct Accessor {
    pub get: Get,
    pub set: Option<Set>,
}

/// What each interface answers, by interface.
#[derive(Default)]
pub struct Table {
    entries: Vec<Option<HashMap<String, Accessor>>>,
}

impl Table {
    fn slot(&self, interface: Interface) -> Option<&HashMap<String, Accessor>> {
        self.entries.get(interface.index())?.as_ref()
    }
}

impl World {
    /// Declare an accessor of `interface`.
    pub fn add_accessor(&mut self, interface: Interface, name: &str, accessor: Accessor) {
        let index = interface.index();
        if self.accessors.entries.len() <= index {
            self.accessors.entries.resize(index + 1, None);
        }
        self.accessors.entries[index]
            .get_or_insert_with(HashMap::new)
            .insert(name.to_owned(), accessor);
    }

    /// Fold what each interface inherits into its own entries. Call once
    /// everything is declared, before a script runs.
    pub fn inherit_accessors(&mut self) {
        for interface in Interface::ALL {
            let Some(inherited) = interface.parent().and_then(|parent| {
                self.accessors
                    .entries
                    .get(parent.index())
                    .and_then(Option::as_ref)
                    .cloned()
            }) else {
                continue;
            };
            let own = self.accessors.entries[interface.index()].get_or_insert_with(HashMap::new);
            for (name, accessor) in inherited {
                own.entry(name).or_insert(accessor);
            }
        }
    }

    /// The accessor `interface` has for `name`.
    pub fn accessor(&self, interface: Interface, name: &str) -> Option<Accessor> {
        self.accessors.slot(interface)?.get(name).cloned()
    }
}

/// Declare an accessor of `interface`: `name` read through `get`, and
/// written through `set` when there is one.
pub fn declare(
    scope: &PinScope<'_, '_, ()>,
    interface: Interface,
    name: &str,
    get: Get,
    set: Option<Set>,
) {
    interop::world_mut(scope).add_accessor(interface, name, Accessor { get, set });
}

/// Put the descriptor on `interface`'s prototype, where scripts can read
/// it. It answers through the tables like an instance does.
pub fn describe(
    scope: &PinScope<'_, '_, ()>,
    templates: &Templates<'_>,
    interface: Interface,
    name: &str,
    writable: bool,
) {
    let key = interop::name(scope, name);
    let configuration = v8::AccessorConfiguration::new(trampoline_get)
        .property_attribute(v8::PropertyAttribute::DONT_ENUM);
    let configuration = if writable {
        configuration.setter(trampoline_set)
    } else {
        configuration
    };
    templates
        .prototype(scope, interface)
        .set_accessor_with_configuration(key, configuration);
}

/// Answer the accessors of everything that wraps a node or an event
/// through its instance. Call after the interfaces are installed, and
/// before any template turns into a function.
pub fn intercept(scope: &PinScope<'_, '_, ()>, templates: &Templates<'_>) {
    for interface in Interface::ALL {
        if wraps(interface) {
            templates
                .instance(scope, interface)
                .set_named_property_handler(
                    v8::NamedPropertyHandlerConfiguration::new()
                        .getter(intercepted_get)
                        .setter(intercepted_set)
                        .flags(v8::PropertyHandlerFlags::ONLY_INTERCEPT_STRINGS),
                );
        }
    }
}

/// Whether instances of `interface` still have accessors declared this
/// way: the events, until the generator takes them. Every node interface
/// has its accessors generated as real functions on the prototype, the
/// window's are the global object's own, and the collections and facets
/// have handlers of their own.
fn wraps(interface: Interface) -> bool {
    use Interface::*;
    matches!(
        interface,
        Event | CustomEvent | UiEvent | MouseEvent | KeyboardEvent
    )
}

/// The interface of the wrapper `holder`.
fn interface_of(scope: &PinScope<'_, '_>, holder: Local<'_, v8::Object>) -> Option<Interface> {
    let (tag, key) = interop::load(holder, scope)?;
    match tag {
        interop::NODE | interop::EVENT => Some(interop::world(scope).wrapper_interface(tag, key)),
        _ => None,
    }
}

/// The accessor `name` names on the interface `holder` shows.
fn lookup(
    scope: &PinScope<'_, '_>,
    holder: Local<'_, v8::Object>,
    name: Local<'_, v8::Name>,
) -> Option<Accessor> {
    let interface = interface_of(scope, holder)?;
    interop::world(scope).accessor(interface, &name.to_rust_string_lossy(scope))
}

/// A read on an instance.
fn intercepted_get<'s, 'i, 'a, 'r>(
    scope: &mut PinScope<'s, 'i>,
    name: Local<'a, v8::Name>,
    args: PropArgs<'a>,
    rv: ReturnValue<'r, v8::Value>,
) -> Intercepted {
    let Some(accessor) = lookup(scope, args.holder(), name) else {
        return Intercepted::kNo;
    };
    (accessor.get)(scope, name, args, rv);
    Intercepted::kYes
}

/// A write on an instance.
fn intercepted_set<'s, 'i, 'a, 'r>(
    scope: &mut PinScope<'s, 'i>,
    name: Local<'a, v8::Name>,
    value: Local<'a, Value>,
    args: PropArgs<'a>,
    mut rv: ReturnValue<'r, v8::Boolean>,
) -> Intercepted {
    let Some(accessor) = lookup(scope, args.holder(), name) else {
        return Intercepted::kNo;
    };
    // A read-only accessor takes the write quietly, or refuses it when the
    // script is strict, which V8 reports when the write is left unset.
    if let Some(set) = accessor.set {
        set(scope, name, value, args);
        rv.set_bool(true);
    }
    Intercepted::kYes
}

/// The getter of a prototype's descriptor. Reached directly, as when a
/// script reads `Node.prototype.nodeType`, there is no receiver to answer
/// for, so it says nothing, which V8 reports as an illegal invocation of a
/// read-only accessor; on a wrapper, it answers as the wrapper's own
/// property would.
fn trampoline_get<'s, 'i, 'a, 'r>(
    scope: &mut PinScope<'s, 'i>,
    name: Local<'a, v8::Name>,
    args: PropArgs<'a>,
    rv: ReturnValue<'r, v8::Value>,
) {
    if let Some(accessor) = lookup(scope, args.holder(), name) {
        (accessor.get)(scope, name, args, rv);
    }
}

/// The setter of a prototype's descriptor, when the accessor has one.
fn trampoline_set<'s, 'i, 'a>(
    scope: &mut PinScope<'s, 'i>,
    name: Local<'a, v8::Name>,
    value: Local<'a, Value>,
    args: PropArgs<'a>,
    _rv: ReturnValue<()>,
) {
    if let Some(set) = lookup(scope, args.holder(), name).and_then(|accessor| accessor.set) {
        set(scope, name, value, args);
    }
}
