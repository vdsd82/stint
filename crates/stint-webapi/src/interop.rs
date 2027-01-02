//! Talking to JavaScript from the native functions: reading arguments,
//! building values, and wrapping nodes and events.
//!
//! Every native function follows the same shape. It reads its receiver and
//! arguments, borrows the [`World`] just long enough to do its work, and
//! builds its result. Nothing it borrows outlives a call into JavaScript.

use std::cell::{Ref, RefCell, RefMut};

use stint_dom::NodeKey;
use stint_js::{JsError, key, wrappers::WrapperTable};
use v8::{
    Context, Function, FunctionCallbackArguments, Global, Local, PinScope,
    PropertyCallbackArguments, ReturnValue, Value,
};

use crate::world::{Interface, Target, World};

/// What a wrapper wraps: a tag saying which kind, and the key of the node
/// or event inside that kind.
pub type Tagged = (u32, NodeKey);

/// A node of the document.
pub const NODE: u32 = 0;
/// An event.
pub const EVENT: u32 = 1;
/// A platform object, such as a `URL` or a `NodeList`; the key is its
/// place in the store.
pub const PLATFORM: u32 = 5;

/// Internal fields of a wrapper: index, generation and tag.
pub const FIELDS: usize = key::FIELD_COUNT + 1;

/// Every realm of the isolate, by id: the page's frames are one each, and
/// a worker is the one of its own isolate.
///
/// Each world is borrowed on its own, so that holding one keeps nothing
/// from reaching another, or the windows.
#[derive(Default)]
pub struct Realms {
    /// What each realm's scripts can reach.
    worlds: Vec<RefCell<World>>,
    /// Each realm's context, for reaching its window from another, and
    /// for entering it.
    contexts: Vec<Global<Context>>,
}

/// The isolate slot the native functions read.
pub type Slot = Realms;

impl Realms {
    /// Keep another realm, under the id it answers to.
    pub fn push(&mut self, world: World, context: Global<Context>) -> u32 {
        self.worlds.push(RefCell::new(world));
        self.contexts.push(context);
        (self.worlds.len() - 1) as u32
    }

    /// The realm's window.
    fn window<'s>(&self, scope: &PinScope<'s, '_>, realm: u32) -> Local<'s, v8::Object> {
        Local::new(scope, &self.contexts[realm as usize]).global(scope)
    }
}

/// How many low bits of a wrapper's tag say what it wraps; the realm it
/// belongs to is above them, so that a node of one frame is never taken
/// for a node of another with the same key.
const KIND: u32 = 8;

/// The kind of thing a wrapper wraps, whatever realm it is of.
pub fn kind_of(tag: u32) -> u32 {
    tag & ((1 << KIND) - 1)
}

/// The realm a wrapper's thing belongs to.
pub fn realm_of(tag: u32) -> u32 {
    tag >> KIND
}

/// A wrapper's tag for a thing of the realm being acted on.
pub fn tagged(scope: &PinScope<'_, '_>, kind: u32) -> u32 {
    kind | (realm(scope) << KIND)
}

/// The realm being acted on: the one whose context is entered, which a
/// native called on another frame's node enters for its length.
pub fn realm(scope: &PinScope<'_, '_>) -> u32 {
    let which = scope
        .get_current_context()
        .get_slot::<u32>()
        .expect("a realm's context");
    *which
}

/// Run `body` in the realm `of`, entering its context if it is not the
/// one entered: what it reads and changes is that frame's, as a native
/// called on another frame's node must, and what it makes of the frame's
/// templates is made there, where its prototypes are complete.
pub fn in_realm<'s, 'i, R>(
    scope: &mut PinScope<'s, 'i>,
    of: u32,
    body: impl FnOnce(&mut PinScope<'s, 'i>) -> R,
) -> R {
    if of == realm(scope) {
        return body(scope);
    }
    let context = Local::new(scope, &realms(scope).contexts[of as usize]);
    let mut entered = v8::ContextScope::new(scope, context);
    body(&mut entered)
}

/// The realm that answers for `object`: the one whose wrapper it is, or
/// whose window it is, or the one whose window keeps it, its objects
/// having been made there. [`None`] for what no realm knows.
pub fn owner<'s>(scope: &PinScope<'s, '_>, object: Local<'s, v8::Object>) -> Option<u32> {
    if let Some((tag, _)) = load(object, scope) {
        return Some(realm_of(tag));
    }
    if let Some(of) = window_of(scope, object) {
        return Some(of);
    }
    let table = realms(scope);
    let made = object.get_creation_context(scope)?.global(scope);
    (0..table.contexts.len())
        .find(|&id| made.strict_equals(Local::new(scope, &table.contexts[id]).global(scope).into()))
        .map(|id| id as u32)
}

/// The realm whose window `object` is, if it is one.
pub fn window_of<'s>(scope: &PinScope<'s, '_>, object: Local<'s, v8::Object>) -> Option<u32> {
    let here = realm(scope);
    if object.strict_equals(window_in(scope, here).into()) {
        return Some(here);
    }
    realms(scope)
        .contexts
        .iter()
        .position(|context| object.strict_equals(Local::new(scope, context).global(scope).into()))
        .map(|id| id as u32)
}

/// The realm whose script is running. It is not always the one being acted
/// in: a frame's script that reaches into another frame's window still
/// posts as itself.
pub fn caller(scope: &PinScope<'_, '_>) -> u32 {
    scope
        .get_entered_or_microtask_context()
        .get_slot::<u32>()
        .map_or_else(|| realm(scope), |which| *which)
}

/// Whether the realm being acted in reaches the realm `of`: the two are
/// of one origin, as their security tokens say.
pub fn reaches(scope: &PinScope<'_, '_>, of: u32) -> bool {
    let here = scope.get_current_context().get_security_token(scope);
    let there = Local::new(scope, &realms(scope).contexts[of as usize]);
    let there = there.get_security_token(scope);
    here.strict_equals(there)
}

/// Run `body` in the realm that answers for `object`.
pub fn in_owner<'s, 'i, R>(
    scope: &mut PinScope<'s, 'i>,
    object: Local<'s, v8::Object>,
    body: impl FnOnce(&mut PinScope<'s, 'i>) -> R,
) -> R {
    match owner(scope, object) {
        Some(of) => in_realm(scope, of, body),
        None => body(scope),
    }
}

// The callbacks a window's members and a window's objects are registered
// with. Each answers in the realm of what it was asked of, so that a
// same-origin frame reading `parent.document` reads the parent's, and
// `frame.contentWindow.setTimeout` sets the frame's timer. Each takes the
// callback it wraps and gives one to register in its place.

/// A method, asked of its receiver.
pub fn called<F>(callback: F) -> impl for<'s, 'i> Fn(&mut PinScope<'s, 'i>, Args<'s>, Rv<'s>) + Copy
where
    F: Copy + for<'s, 'i> Fn(&mut PinScope<'s, 'i>, Args<'s>, Rv<'s>),
{
    move |scope, args, rv| in_owner(scope, args.this(), |scope| callback(scope, args, rv))
}

/// An accessor's getter.
pub fn read<F>(
    callback: F,
) -> impl for<'s, 'i, 'r> Fn(
    &mut PinScope<'s, 'i>,
    Local<'s, v8::Name>,
    PropArgs<'s>,
    ReturnValue<'r, Value>,
) + Copy
where
    F: Copy
        + for<'s, 'i, 'r> Fn(
            &mut PinScope<'s, 'i>,
            Local<'s, v8::Name>,
            PropArgs<'s>,
            ReturnValue<'r, Value>,
        ),
{
    move |scope, name, args, rv| {
        in_owner(scope, args.holder(), |scope| {
            callback(scope, name, args, rv)
        })
    }
}

/// An accessor's setter.
pub fn written<F>(
    callback: F,
) -> impl for<'s, 'i, 'r> Fn(
    &mut PinScope<'s, 'i>,
    Local<'s, v8::Name>,
    Local<'s, Value>,
    PropArgs<'s>,
    ReturnValue<'r, ()>,
) + Copy
where
    F: Copy
        + for<'s, 'i, 'r> Fn(
            &mut PinScope<'s, 'i>,
            Local<'s, v8::Name>,
            Local<'s, Value>,
            PropArgs<'s>,
            ReturnValue<'r, ()>,
        ),
{
    move |scope, name, value, args, rv| {
        in_owner(scope, args.holder(), |scope| {
            callback(scope, name, value, args, rv)
        })
    }
}

/// A property handler's getter, by name.
pub fn asked<F>(
    callback: F,
) -> impl for<'s, 'i, 'r> Fn(
    &mut PinScope<'s, 'i>,
    Local<'s, v8::Name>,
    PropArgs<'s>,
    ReturnValue<'r, Value>,
) -> v8::Intercepted
+ Copy
where
    F: Copy
        + for<'s, 'i, 'r> Fn(
            &mut PinScope<'s, 'i>,
            Local<'s, v8::Name>,
            PropArgs<'s>,
            ReturnValue<'r, Value>,
        ) -> v8::Intercepted,
{
    move |scope, name, args, rv| {
        in_owner(scope, args.holder(), |scope| {
            callback(scope, name, args, rv)
        })
    }
}

/// A property handler's setter, by name.
pub fn given<F>(
    callback: F,
) -> impl for<'s, 'i, 'r> Fn(
    &mut PinScope<'s, 'i>,
    Local<'s, v8::Name>,
    Local<'s, Value>,
    PropArgs<'s>,
    ReturnValue<'r, v8::Boolean>,
) -> v8::Intercepted
+ Copy
where
    F: Copy
        + for<'s, 'i, 'r> Fn(
            &mut PinScope<'s, 'i>,
            Local<'s, v8::Name>,
            Local<'s, Value>,
            PropArgs<'s>,
            ReturnValue<'r, v8::Boolean>,
        ) -> v8::Intercepted,
{
    move |scope, name, value, args, rv| {
        in_owner(scope, args.holder(), |scope| {
            callback(scope, name, value, args, rv)
        })
    }
}

/// A property handler's query, by name.
pub fn queried<F>(
    callback: F,
) -> impl for<'s, 'i, 'r> Fn(
    &mut PinScope<'s, 'i>,
    Local<'s, v8::Name>,
    PropArgs<'s>,
    ReturnValue<'r, v8::Integer>,
) -> v8::Intercepted
+ Copy
where
    F: Copy
        + for<'s, 'i, 'r> Fn(
            &mut PinScope<'s, 'i>,
            Local<'s, v8::Name>,
            PropArgs<'s>,
            ReturnValue<'r, v8::Integer>,
        ) -> v8::Intercepted,
{
    move |scope, name, args, rv| {
        in_owner(scope, args.holder(), |scope| {
            callback(scope, name, args, rv)
        })
    }
}

/// A property handler's deleter.
pub fn removed<F>(
    callback: F,
) -> impl for<'s, 'i, 'r> Fn(
    &mut PinScope<'s, 'i>,
    Local<'s, v8::Name>,
    PropArgs<'s>,
    ReturnValue<'r, v8::Boolean>,
) -> v8::Intercepted
+ Copy
where
    F: Copy
        + for<'s, 'i, 'r> Fn(
            &mut PinScope<'s, 'i>,
            Local<'s, v8::Name>,
            PropArgs<'s>,
            ReturnValue<'r, v8::Boolean>,
        ) -> v8::Intercepted,
{
    move |scope, name, args, rv| {
        in_owner(scope, args.holder(), |scope| {
            callback(scope, name, args, rv)
        })
    }
}

/// A property handler's enumerator, of names or of indices.
pub fn named<F>(
    callback: F,
) -> impl for<'s, 'i, 'r> Fn(&mut PinScope<'s, 'i>, PropArgs<'s>, ReturnValue<'r, v8::Array>) + Copy
where
    F: Copy + for<'s, 'i, 'r> Fn(&mut PinScope<'s, 'i>, PropArgs<'s>, ReturnValue<'r, v8::Array>),
{
    move |scope, args, rv| in_owner(scope, args.holder(), |scope| callback(scope, args, rv))
}

/// A property handler's getter, by index.
pub fn item<F>(
    callback: F,
) -> impl for<'s, 'i, 'r> Fn(
    &mut PinScope<'s, 'i>,
    u32,
    PropArgs<'s>,
    ReturnValue<'r, Value>,
) -> v8::Intercepted
+ Copy
where
    F: Copy
        + for<'s, 'i, 'r> Fn(
            &mut PinScope<'s, 'i>,
            u32,
            PropArgs<'s>,
            ReturnValue<'r, Value>,
        ) -> v8::Intercepted,
{
    move |scope, index, args, rv| {
        in_owner(scope, args.holder(), |scope| {
            callback(scope, index, args, rv)
        })
    }
}

/// Whether a wrapper's thing belongs to another realm than the one being
/// acted on. A node or an event from another frame is not an argument a
/// native takes: its key is of another document.
pub fn foreign(scope: &PinScope<'_, '_>, tag: u32) -> bool {
    realm_of(tag) != realm(scope)
}

/// Install what the native functions read, once per isolate.
pub fn install(scope: &mut PinScope<'_, '_, ()>) {
    scope.set_slot(Slot::default());
}

/// A realm's world, by id.
pub fn world_in<'s>(scope: &'s PinScope<'s, '_>, realm: u32) -> Ref<'s, World> {
    realms(scope).worlds[realm as usize].borrow()
}

/// A realm's world, by id, to change.
pub fn world_in_mut<'s>(scope: &'s PinScope<'s, '_>, realm: u32) -> RefMut<'s, World> {
    realms(scope).worlds[realm as usize].borrow_mut()
}

fn realms<'s>(scope: &'s PinScope<'s, '_>) -> &'s Slot {
    scope.get_slot::<Slot>().expect("the realms")
}

/// The exception is already on its way to JavaScript.
#[derive(Debug)]
pub struct Thrown;

/// A method call, as V8 hands it over.
pub type Args<'s> = FunctionCallbackArguments<'s>;
/// An accessor call, as V8 hands it over.
pub type PropArgs<'s> = PropertyCallbackArguments<'s>;
/// What a native function answers with.
pub type Rv<'s> = ReturnValue<'s, Value>;

/// Borrow the world being acted on.
pub fn world<'a>(scope: &'a PinScope<'a, '_>) -> Ref<'a, World> {
    world_in(scope, realm(scope))
}

/// Borrow the world being acted on, to change it.
pub fn world_mut<'a>(scope: &'a PinScope<'a, '_>) -> RefMut<'a, World> {
    world_in_mut(scope, realm(scope))
}

/// Change the document, and have those told who hear of attributes: a
/// custom element at once, the observers when the script is done.
pub fn change<R>(
    scope: &mut PinScope<'_, '_>,
    change: impl FnOnce(&mut stint_dom::Document) -> R,
) -> R {
    let (result, noted, reactions) = world_mut(scope).with_document_mut(|document| {
        let before = document.has_noted();
        let result = change(document);
        (
            result,
            !before && document.has_noted(),
            document.take_reactions(),
        )
    });
    if noted {
        crate::hooks::observed(scope);
    }
    if !reactions.is_empty() {
        crate::hooks::react(scope, reactions);
    }
    result
}

/// Parse more of a document that a script writes, and tell who watches it.
pub(crate) fn feed(scope: &mut PinScope<'_, '_>, text: &str) {
    let before = world_mut(scope).with_document(stint_dom::Document::has_noted);
    world_mut(scope).feed(text.as_bytes());
    let (noted, reactions) = world_mut(scope)
        .with_document_mut(|document| (!before && document.has_noted(), document.take_reactions()));
    if noted {
        crate::hooks::observed(scope);
    }
    if !reactions.is_empty() {
        crate::hooks::react(scope, reactions);
    }
}

/// Throw a `TypeError`.
pub fn throw(scope: &PinScope<'_, '_>, message: impl AsRef<str>) -> Thrown {
    let message = v8::String::new(scope, message.as_ref()).expect("out of memory");
    let exception = v8::Exception::type_error(scope, message);
    scope.throw_exception(exception);
    Thrown
}

/// Throw a `SyntaxError`.
pub fn syntax_error(scope: &PinScope<'_, '_>, message: impl AsRef<str>) -> Thrown {
    let message = v8::String::new(scope, message.as_ref()).expect("out of memory");
    scope.throw_exception(v8::Exception::syntax_error(scope, message));
    Thrown
}

/// Refuse a receiver that is not what the interface expects.
pub fn illegal(scope: &PinScope<'_, '_>) -> Thrown {
    throw(scope, "Illegal invocation")
}

/// Run a native function's body and hand JavaScript its result. A
/// [`Thrown`] means JavaScript already has the exception.
pub fn run<'s, 'i>(
    scope: &mut PinScope<'s, 'i>,
    rv: &mut Rv<'s>,
    body: impl FnOnce(&mut PinScope<'s, 'i>) -> Result<Local<'s, Value>, Thrown>,
) {
    if let Ok(value) = body(scope) {
        rv.set(value);
    }
}

/// Run a setter's body.
pub fn run_setter<'s, 'i>(
    scope: &mut PinScope<'s, 'i>,
    body: impl FnOnce(&mut PinScope<'s, 'i>) -> Result<(), Thrown>,
) {
    let _ = body(scope);
}

// ---- Values ----

/// A JavaScript string.
pub fn text<'s>(scope: &PinScope<'s, '_, ()>, value: &str) -> Local<'s, v8::String> {
    v8::String::new(scope, value).expect("out of memory")
}

/// A property name.
pub fn name<'s>(scope: &PinScope<'s, '_, ()>, value: &str) -> Local<'s, v8::Name> {
    text(scope, value).cast()
}

/// A string as a value.
pub fn string<'s>(scope: &PinScope<'s, '_, ()>, value: &str) -> Local<'s, Value> {
    text(scope, value).cast()
}

/// A string, or `null`.
pub fn opt_string<'s>(scope: &PinScope<'s, '_, ()>, value: Option<&str>) -> Local<'s, Value> {
    match value {
        Some(value) => string(scope, value),
        None => null(scope),
    }
}

pub fn boolean<'s>(scope: &PinScope<'s, '_, ()>, value: bool) -> Local<'s, Value> {
    v8::Boolean::new(scope, value).cast()
}

pub fn number<'s>(scope: &PinScope<'s, '_, ()>, value: f64) -> Local<'s, Value> {
    v8::Number::new(scope, value).cast()
}

pub fn null<'s>(scope: &PinScope<'s, '_, ()>) -> Local<'s, Value> {
    v8::null(scope).cast()
}

pub fn undefined<'s>(scope: &PinScope<'s, '_, ()>) -> Local<'s, Value> {
    v8::undefined(scope).cast()
}

/// A kept handle, as a local again.
pub fn local<'s, T>(scope: &PinScope<'s, '_, ()>, kept: &Global<T>) -> Local<'s, T> {
    v8::Local::new(scope, kept)
}

/// The object a value is, when it is one.
pub fn object_of<'s>(
    scope: &PinScope<'s, '_>,
    value: Local<'_, Value>,
) -> Option<Local<'s, v8::Object>> {
    value.is_object().then(|| value.to_object(scope)).flatten()
}

/// A new plain object.
pub fn object<'s>(scope: &PinScope<'s, '_>) -> Local<'s, v8::Object> {
    v8::Object::new(scope)
}

/// An object made from `template`.
pub fn instance<'s>(
    scope: &PinScope<'s, '_>,
    template: &Global<v8::ObjectTemplate>,
) -> Option<Local<'s, v8::Object>> {
    local(scope, template).new_instance(scope)
}

/// An array of the values.
pub fn array<'s, I>(scope: &PinScope<'s, '_>, values: I) -> Local<'s, v8::Array>
where
    I: IntoIterator<Item = Local<'s, Value>>,
{
    let values: Vec<_> = values.into_iter().collect();
    let array = v8::Array::new(scope, values.len() as i32);
    for (index, value) in values.iter().enumerate() {
        let _ = array.set_index(scope, index as u32, *value);
    }
    array
}

/// A plain object with `properties` on it.
pub fn record<'s, I>(scope: &PinScope<'s, '_>, properties: I) -> Local<'s, v8::Object>
where
    I: IntoIterator<Item = (&'static str, Local<'s, Value>)>,
{
    let object = object(scope);
    for (key, value) in properties {
        let _ = object.set(scope, name(scope, key).cast(), value);
    }
    object
}

/// An object with a prototype and own index properties, the way a
/// `NodeList` or an `HTMLCollection` behaves.
pub fn collection<'s, I>(
    scope: &PinScope<'s, '_>,
    prototype: &Global<v8::Object>,
    values: I,
) -> Local<'s, v8::Object>
where
    I: IntoIterator<Item = Local<'s, Value>>,
{
    let object = object(scope);
    let _ = object.set_prototype(scope, local(scope, prototype).cast());
    let mut length = 0u32;
    for value in values {
        let _ = object.set_index(scope, length, value);
        length += 1;
    }
    let _ = object.set(
        scope,
        name(scope, "length").cast(),
        number(scope, f64::from(length)),
    );
    object
}

/// The window of the realm being acted on, as JavaScript sees it.
pub fn window<'s>(scope: &PinScope<'s, '_>) -> Local<'s, v8::Object> {
    window_in(scope, realm(scope))
}

/// The window of the realm `realm`, whichever realm's script is running.
pub fn window_in<'s>(scope: &PinScope<'s, '_>, realm: u32) -> Local<'s, v8::Object> {
    realms(scope).window(scope, realm)
}

/// The prototype of `interface`.
pub fn prototype(scope: &PinScope<'_, '_>, interface: Interface) -> Option<Global<v8::Object>> {
    world(scope)
        .interfaces()
        .map(|set| set.prototype(interface))
}

// ---- Wrapper keys ----

/// Store what a wrapper wraps.
pub fn store(
    wrapper: Local<'_, v8::Object>,
    scope: &PinScope<'_, '_>,
    tag: u32,
    key: NodeKey,
) -> bool {
    let index =
        wrapper.set_internal_field(0, v8::Integer::new_from_unsigned(scope, key.index).cast());
    let generation = wrapper.set_internal_field(
        1,
        v8::Integer::new_from_unsigned(scope, key.generation).cast(),
    );
    // The tag says the kind, and above it the realm the thing is of.
    let tag = tagged(scope, tag);
    let tag = wrapper.set_internal_field(2, v8::Integer::new_from_unsigned(scope, tag).cast());
    index && generation && tag
}

/// What a wrapper wraps. `None` for anything that is not a wrapper.
pub fn load(wrapper: Local<'_, v8::Object>, scope: &PinScope<'_, '_>) -> Option<Tagged> {
    if wrapper.internal_field_count() < FIELDS {
        return None;
    }
    let field = |index: usize| {
        let value = wrapper.get_internal_field(scope, index)?.cast::<Value>();
        value
            .is_uint32()
            .then(|| value.uint32_value(scope))
            .flatten()
    };
    Some((
        field(2)?,
        NodeKey {
            index: field(0)?,
            generation: field(1)?,
        },
    ))
}

fn alive(scope: &PinScope<'_, '_>, realm: u32, key: NodeKey) -> bool {
    world_in(scope, realm).with_document(|document| document.contains(key))
}

/// The node a wrapper wraps, if its document still has it.
pub fn node_of(scope: &PinScope<'_, '_>, wrapper: Local<'_, v8::Object>) -> Option<NodeKey> {
    let (tag, key) = load(wrapper, scope)?;
    (kind_of(tag) == NODE && alive(scope, realm_of(tag), key)).then_some(key)
}

/// What a wrapper of any kind wraps, if what it wraps is still there.
pub fn tagged_of(scope: &PinScope<'_, '_>, wrapper: Local<'_, v8::Object>) -> Option<Tagged> {
    let tagged = load(wrapper, scope)?;
    live(scope, tagged).then_some(tagged)
}

/// Whether what a wrapper wraps still exists: the event, the platform
/// object, or the node.
fn live(scope: &PinScope<'_, '_>, (tag, key): Tagged) -> bool {
    let realm = realm_of(tag);
    match kind_of(tag) {
        EVENT => world_in(scope, realm).event(key).is_some(),
        PLATFORM => world_in(scope, realm).platform_objects.get(key).is_some(),
        NODE => alive(scope, realm, key),
        _ => false,
    }
}

/// The node the method was called on.
pub fn this_node<'s>(scope: &PinScope<'s, '_>, args: &Args<'s>) -> Result<NodeKey, Thrown> {
    node_of(scope, args.this()).ok_or_else(|| illegal(scope))
}

/// The node whose property was read or written.
pub fn holder_node(
    scope: &PinScope<'_, '_>,
    holder: Local<'_, v8::Object>,
) -> Result<NodeKey, Thrown> {
    node_of(scope, holder).ok_or_else(|| illegal(scope))
}

/// What the property was read or written on, of any wrapper kind.
pub fn holder_tagged(
    scope: &PinScope<'_, '_>,
    holder: Local<'_, v8::Object>,
) -> Result<Tagged, Thrown> {
    tagged_of(scope, holder).ok_or_else(|| illegal(scope))
}

/// The node whose property was read or written, whichever wrapper kind
/// carries it.
pub fn holder_element(
    scope: &PinScope<'_, '_>,
    holder: Local<'_, v8::Object>,
) -> Result<NodeKey, Thrown> {
    tagged_of(scope, holder)
        .map(|(_, key)| key)
        .ok_or_else(|| illegal(scope))
}

/// What the method was called on, of any wrapper kind.
pub fn this_tagged<'s>(scope: &PinScope<'s, '_>, args: &Args<'s>) -> Result<Tagged, Thrown> {
    tagged_of(scope, args.this()).ok_or_else(|| illegal(scope))
}

// ---- Arguments ----

pub fn node_arg<'s>(
    scope: &PinScope<'s, '_>,
    args: &Args<'s>,
    index: i32,
) -> Result<NodeKey, Thrown> {
    node_value(scope, args.get(index))
        .map_err(|_| throw(scope, format!("argument {} is not a Node", index + 1)))
}

/// The node a value is.
pub fn node_value(scope: &PinScope<'_, '_>, value: Local<'_, Value>) -> Result<NodeKey, Thrown> {
    let wrapper = object_of(scope, value).ok_or(Thrown)?;
    node_of(scope, wrapper).ok_or(Thrown)
}

/// A member of an options object as it is, when it is there.
pub fn option_value<'s>(
    scope: &PinScope<'s, '_>,
    args: &Args<'s>,
    index: i32,
    key: &str,
) -> Option<Local<'s, Value>> {
    let options = object_of(scope, args.get(index))?;
    let value = options.get(scope, name(scope, key).cast())?;
    (!value.is_undefined()).then_some(value)
}

pub fn optional_node_arg<'s>(
    scope: &PinScope<'s, '_>,
    args: &Args<'s>,
    index: i32,
) -> Result<Option<NodeKey>, Thrown> {
    if args.get(index).is_null_or_undefined() {
        return Ok(None);
    }
    node_arg(scope, args, index).map(Some)
}

/// JavaScript's `ToString`.
pub fn to_string(scope: &PinScope<'_, '_>, value: Local<'_, Value>) -> Result<String, Thrown> {
    let string = value.to_string(scope).ok_or(Thrown)?;
    Ok(string.to_rust_string_lossy(scope))
}

pub fn string_arg<'s>(
    scope: &PinScope<'s, '_>,
    args: &Args<'s>,
    index: i32,
) -> Result<String, Thrown> {
    to_string(scope, args.get(index))
}

pub fn optional_string_arg<'s>(
    scope: &PinScope<'s, '_>,
    args: &Args<'s>,
    index: i32,
) -> Result<Option<String>, Thrown> {
    let value = args.get(index);
    if value.is_null_or_undefined() {
        return Ok(None);
    }
    to_string(scope, value).map(Some)
}

/// A number; a missing or `undefined` argument gives `default`.
pub fn number_arg<'s>(
    scope: &PinScope<'s, '_>,
    args: &Args<'s>,
    index: i32,
    default: f64,
) -> Result<f64, Thrown> {
    let value = args.get(index);
    if value.is_undefined() {
        return Ok(default);
    }
    value.number_value(scope).ok_or(Thrown)
}

/// A boolean; a missing or `undefined` argument gives `default`.
pub fn boolean_arg<'s>(
    scope: &PinScope<'s, '_>,
    args: &Args<'s>,
    index: i32,
    default: bool,
) -> Result<bool, Thrown> {
    let value = args.get(index);
    if value.is_undefined() {
        return Ok(default);
    }
    Ok(value.boolean_value(scope))
}

/// A listener as `addEventListener` was given it.
#[derive(Clone)]
pub struct Callback {
    /// What is called: the function, or for an object a function that
    /// calls its `handleEvent`.
    pub callback: Global<Function>,
    /// The function, or the object, the script gave: what says a listener
    /// is the same one as another.
    pub original: Global<Value>,
}

/// A listener, which a script may give as a function or as an object with
/// `handleEvent`. `None` for `null` or `undefined`. What is neither is
/// refused, as the DOM Standard words it for argument `position` of an
/// operation.
pub fn listener(
    scope: &mut PinScope<'_, '_>,
    value: Local<'_, Value>,
    operation: &str,
    interface: &str,
    position: usize,
) -> Result<Option<Callback>, Thrown> {
    if value.is_null_or_undefined() {
        return Ok(None);
    }
    let original = Global::new(scope, value);
    if value.is_function() {
        let function = value.to_object(scope).ok_or(Thrown)?.cast::<Function>();
        return Ok(Some(Callback {
            callback: Global::new(scope, function),
            original,
        }));
    }
    let Some(listener) = object_of(scope, value) else {
        return Err(throw(
            scope,
            format!(
                "Failed to execute '{operation}' on '{interface}': parameter {position} is not of type 'EventListener'."
            ),
        ));
    };
    // `handleEvent` is looked up each time the listener is called, as a
    // browser looks it up.
    let callback = Function::builder(call_handle_event)
        .data(listener.cast())
        .build(scope)
        .ok_or(Thrown)?;
    Ok(Some(Callback {
        callback: Global::new(scope, callback),
        original,
    }))
}

/// Call the `handleEvent` of the listener object a callback carries.
fn call_handle_event<'s>(scope: &mut PinScope<'s, '_>, args: Args<'s>, mut rv: Rv<'s>) {
    let listener: Local<'s, v8::Object> = args.data().cast();
    let handle = listener
        .get(scope, name(scope, "handleEvent").cast())
        .filter(|handle| handle.is_function());
    let Some(handle) = handle else {
        throw(
            scope,
            "Failed to execute 'handleEvent' on 'EventListener': The listener has no 'handleEvent'.",
        );
        return;
    };
    if let Some(value) = handle
        .cast::<Function>()
        .call(scope, listener.cast(), &[args.get(0)])
    {
        rv.set(value);
    }
}

/// An `on*` handler as it was given: a function. `None` for `null` or
/// `undefined`, which clears it. Anything else is refused, as HTML words
/// it for a property.
pub fn handler(
    scope: &mut PinScope<'_, '_>,
    value: Local<'_, Value>,
    property: &str,
    interface: &str,
) -> Result<Option<Global<Function>>, Thrown> {
    if value.is_null_or_undefined() {
        return Ok(None);
    }
    if !value.is_function() {
        return Err(throw(
            scope,
            format!(
                "Failed to set the '{property}' property on '{interface}': The provided value is not of type 'Function'."
            ),
        ));
    }
    Ok(Some(Global::new(
        scope,
        value.to_object(scope).ok_or(Thrown)?.cast::<Function>(),
    )))
}

/// A kept handle as a kept value, to compare it with another.
pub fn widen(scope: &PinScope<'_, '_>, kept: &Global<Function>) -> Global<Value> {
    Global::new(scope, local(scope, kept).cast::<Value>())
}

/// The function at `index`. `None` for a missing, `null` or `undefined`.
pub fn optional_function_arg<'s>(
    scope: &PinScope<'s, '_>,
    args: &Args<'s>,
    index: i32,
) -> Result<Option<Global<v8::Function>>, Thrown> {
    let value = args.get(index);
    if value.is_null_or_undefined() {
        return Ok(None);
    }
    if !value.is_function() {
        return Err(throw(
            scope,
            format!("argument {} is not a function", index + 1),
        ));
    }
    let function = value.to_object(scope).ok_or(Thrown)?.cast::<v8::Function>();
    Ok(Some(Global::new(scope, function)))
}

/// A flag of an event-listener options argument, which may be a boolean
/// standing in for `capture`, or an object.
pub fn option_flag<'s>(
    scope: &PinScope<'s, '_>,
    args: &Args<'s>,
    index: i32,
    flag: &str,
) -> Result<bool, Thrown> {
    let value = args.get(index);
    if value.is_boolean() {
        return Ok(flag == "capture" && value.boolean_value(scope));
    }
    if let Some(options) = object_of(scope, value) {
        let flag = options.get(scope, name(scope, flag).cast()).ok_or(Thrown)?;
        return Ok(flag.boolean_value(scope));
    }
    Ok(false)
}

/// A member of an options object: `key` as a string, when it is there.
pub fn option_string<'s>(
    scope: &PinScope<'s, '_>,
    args: &Args<'s>,
    index: i32,
    key: &str,
) -> Result<Option<String>, Thrown> {
    let value = args.get(index);
    let Some(options) = object_of(scope, value) else {
        return Ok(None);
    };
    let value = options.get(scope, name(scope, key).cast()).ok_or(Thrown)?;
    if value.is_undefined() {
        return Ok(None);
    }
    to_string(scope, value).map(Some)
}

/// A member of an options object: `key` as a number, when it is there.
pub fn option_number<'s>(
    scope: &PinScope<'s, '_>,
    args: &Args<'s>,
    index: i32,
    key: &str,
) -> Result<Option<f64>, Thrown> {
    let value = args.get(index);
    let Some(options) = object_of(scope, value) else {
        return Ok(None);
    };
    let value = options.get(scope, name(scope, key).cast()).ok_or(Thrown)?;
    if value.is_undefined() {
        return Ok(None);
    }
    value.number_value(scope).ok_or(Thrown).map(Some)
}

/// The event an argument names.
pub fn event_arg<'s>(
    scope: &PinScope<'s, '_>,
    args: &Args<'s>,
    index: i32,
) -> Result<NodeKey, Thrown> {
    let value = args.get(index);
    if let Some(wrapper) = object_of(scope, value)
        && let Some((tag, key)) = load(wrapper, scope)
        && kind_of(tag) == EVENT
        && world_in(scope, realm_of(tag)).event(key).is_some()
    {
        return Ok(key);
    }
    Err(throw(
        scope,
        format!("argument {} is not an Event", index + 1),
    ))
}

// ---- Wrappers ----

/// The JavaScript object for the node `key`, making one the first time.
pub fn wrap_node<'s>(scope: &mut PinScope<'s, '_>, key: NodeKey) -> Option<Local<'s, v8::Object>> {
    let interface = world(scope)
        .with_document(|document| Interface::for_node(document, key))
        .unwrap_or(Interface::Node);
    wrap(scope, NODE, key, interface)
}

/// The JavaScript object for the node `key` of the realm `realm`, making
/// one the first time: what `contentDocument` hands over.
pub fn wrap_node_in<'s>(
    scope: &mut PinScope<'s, '_>,
    realm: u32,
    key: NodeKey,
) -> Option<Local<'s, v8::Object>> {
    in_realm(scope, realm, |scope| wrap_node(scope, key))
}

/// The JavaScript object for the event `key`, making one the first time.
pub fn wrap_event<'s>(scope: &mut PinScope<'s, '_>, key: NodeKey) -> Option<Local<'s, v8::Object>> {
    let interface = world(scope).event_interface(key);
    wrap(scope, EVENT, key, interface)
}

fn wrap<'s>(
    scope: &mut PinScope<'s, '_>,
    tag: u32,
    key: NodeKey,
    interface: Interface,
) -> Option<Local<'s, v8::Object>> {
    let tag = tagged(scope, tag);
    if let Some(wrapper) = WrapperTable::<Tagged>::get(scope, (tag, key)) {
        return Some(wrapper);
    }
    let (template, prototype) = {
        let world = world(scope);
        let set = world.interfaces()?;
        // A form answers to the names of its fields, and a select to the
        // positions of its options. They have a template of their own, so
        // that no other element pays for the asking.
        let fields = interface == Interface::HtmlElement
            && world.with_document(|document| {
                document.is_html_element(key, "form") || document.is_html_element(key, "select")
            });
        match set.form().filter(|_| fields) {
            Some(form) => (
                local(scope, form),
                Some(local(scope, &set.prototype(interface))),
            ),
            None => (local(scope, set.instance(interface)), None),
        }
    };
    let wrapper = template.new_instance(scope)?;
    if let Some(prototype) = prototype {
        wrapper.set_prototype(scope, prototype.cast())?;
    }
    if !store(wrapper, scope, tag, key) {
        return None;
    }
    WrapperTable::<Tagged>::track(scope, (tag, key), wrapper);
    Some(wrapper)
}

/// The JavaScript object for the platform object `key`, making one the
/// first time.
pub fn wrap_platform<'s>(
    scope: &mut PinScope<'s, '_>,
    key: NodeKey,
    interface: Interface,
) -> Option<Local<'s, v8::Object>> {
    wrap(scope, PLATFORM, key, interface)
}

/// The object events are dispatched on: the node's wrapper, or the window.
pub fn wrap_target<'s>(
    scope: &mut PinScope<'s, '_>,
    target: Target,
) -> Option<Local<'s, v8::Object>> {
    match target {
        Target::Window => Some(window(scope)),
        Target::Node(key) => wrap_node(scope, key),
    }
}

/// What iterating `value` yields, by JavaScript's iteration protocol.
/// `None` when JavaScript threw: `value` is not iterable, or its iterator
/// did.
pub fn collect_iterable<'s>(
    scope: &mut PinScope<'s, '_>,
    value: Local<'s, Value>,
) -> Option<Vec<Local<'s, Value>>> {
    let constructor = window(scope)
        .get(scope, name(scope, "Array").cast())?
        .to_object(scope)?;
    let from = constructor.get(scope, name(scope, "from").cast())?;
    if !from.is_function() {
        return None;
    }
    let array = from
        .cast::<v8::Function>()
        .call(scope, constructor.cast(), &[value])?
        .to_object(scope)?;
    let length = array
        .get(scope, name(scope, "length").cast())?
        .number_value(scope)? as u32;
    (0..length)
        .map(|index| array.get_index(scope, index))
        .collect()
}

/// A `NodeList` of the nodes, which does not change after.
pub fn node_list<'s, I>(scope: &mut PinScope<'s, '_>, nodes: I) -> Option<Local<'s, v8::Object>>
where
    I: IntoIterator<Item = NodeKey>,
{
    let nodes: Vec<NodeKey> = nodes.into_iter().collect();
    crate::collection::node_list(scope, nodes)
}

/// An `HTMLCollection` of the elements.
pub fn element_collection<'s, I>(
    scope: &mut PinScope<'s, '_>,
    elements: I,
) -> Option<Local<'s, v8::Object>>
where
    I: IntoIterator<Item = NodeKey>,
{
    let prototype = prototype(scope, Interface::HtmlCollection)?;
    let mut values = Vec::new();
    for key in elements {
        values.push(wrap_node(scope, key).map(Local::cast)?);
    }
    Some(collection(scope, &prototype, values))
}

// ---- Calling JavaScript ----

/// Call `function`. `None` when JavaScript threw; the exception is then
/// pending, and the caller must return at once.
pub fn call<'s>(
    scope: &PinScope<'s, '_>,
    function: &Global<v8::Function>,
    this: Local<'s, Value>,
    args: &[Local<'s, Value>],
) -> Option<Local<'s, Value>> {
    local(scope, function).call(scope, this, args)
}

/// Call a listener and hold on to an exception instead of letting it loose.
/// The boolean it returned, if it did, which is how an `on*` handler says no.
pub fn call_listener<'s>(
    scope: &mut PinScope<'s, '_>,
    function: &Global<v8::Function>,
    this: Local<'s, Value>,
    args: &[Local<'s, Value>],
) -> Result<Option<bool>, JsError> {
    v8::tc_scope!(let tc, scope);
    match call(tc, function, this, args) {
        Some(value) => Ok(value.is_boolean().then(|| value.is_true())),
        None => Err(stint_js::caught!(tc)),
    }
}

/// `JSON.stringify`, or the value as JavaScript prints it.
pub fn stringify<'s>(
    scope: &PinScope<'s, '_>,
    value: Local<'s, Value>,
) -> Option<Local<'s, v8::String>> {
    v8::json::stringify(scope, value)
}

/// How `console` prints one value.
pub fn format_value(scope: &mut PinScope<'_, '_>, value: Local<'_, Value>) -> String {
    if value.is_string() {
        return value.to_rust_string_lossy(scope);
    }
    if let Some(wrapper) = value.to_object(scope) {
        let world = world(scope);
        if let Some((tag, key)) = load(wrapper, scope) {
            return match tag {
                NODE => world.with_document(|document| describe_node(document, key)),
                PLATFORM => {
                    // A `style` prints as its declarations, as a
                    // browser's does.
                    let element = world
                        .platform_objects
                        .get(key)
                        .filter(|object| matches!(object, crate::platform::Object::Style(_)))
                        .and_then(crate::platform::Object::element);
                    element.map_or_else(
                        || "[object Object]".to_owned(),
                        |element| {
                            world.with_document(|document| {
                                document
                                    .attribute(element, "style")
                                    .unwrap_or_default()
                                    .to_owned()
                            })
                        },
                    )
                }
                _ => "[object Object]".to_owned(),
            };
        }
    }
    if value.is_object() && !value.is_function() {
        v8::tc_scope!(let tc, scope);
        // As a browser does, an error prints as its message and where it
        // was thrown. It has nothing JSON would show.
        if value.is_native_error() {
            let name = string(tc, "stack");
            let stack = value.to_object(tc).and_then(|error| error.get(tc, name));
            if let Some(stack) = stack.filter(|stack| stack.is_string()) {
                return stack.to_rust_string_lossy(tc);
            }
            return value.to_rust_string_lossy(tc);
        }
        if let Some(json) = stringify(tc, value) {
            return json.to_rust_string_lossy(tc);
        }
    }
    value.to_rust_string_lossy(scope)
}

/// `console`'s view of its arguments, from `first` on, joined by spaces. A
/// string first argument formats the ones after it, the way `printf` does.
pub fn format_args(scope: &mut PinScope<'_, '_>, args: &Args<'_>, first: i32) -> String {
    let head = args.get(first);
    if head.is_string() {
        let format = head.to_rust_string_lossy(scope);
        return format_with(scope, &format, args, first + 1);
    }
    let mut parts = Vec::new();
    for index in first..args.length() {
        parts.push(format_value(scope, args.get(index)));
    }
    parts.join(" ")
}

/// Fill `%s`, `%d`, `%i`, `%f`, `%o`, `%O`, `%j` and `%c` in `format` from
/// the arguments at `next` on, then add what is left, separated by spaces.
/// A conversion it does not know stands as written.
fn format_with(scope: &mut PinScope<'_, '_>, format: &str, args: &Args<'_>, next: i32) -> String {
    let mut out = String::with_capacity(format.len() + 16);
    let mut index = next;
    let mut letters = format.chars().peekable();
    while let Some(letter) = letters.next() {
        if letter != '%' {
            out.push(letter);
            continue;
        }
        let Some(specifier) = letters.next() else {
            out.push('%');
            break;
        };
        let converts = matches!(specifier, 's' | 'd' | 'i' | 'f' | 'o' | 'O' | 'j' | 'c');
        if specifier == '%' || !converts || index >= args.length() {
            out.push('%');
            out.push(specifier);
            continue;
        }
        let value = args.get(index);
        index += 1;
        match specifier {
            's' => out.push_str(&format_value(scope, value)),
            'd' | 'i' | 'f' => {
                let number = value.number_value(scope).unwrap_or(f64::NAN);
                if number.is_finite() {
                    let number = if specifier == 'f' {
                        number
                    } else {
                        number.trunc()
                    };
                    out.push_str(&format!("{number}"));
                } else {
                    out.push_str("NaN");
                }
            }
            // `%c` styles the text in a browser's console; here it only
            // uses up its argument.
            'c' => {}
            _ => out.push_str(&format_value(scope, value)),
        }
    }
    let mut rest = Vec::new();
    for at in index..args.length() {
        rest.push(format_value(scope, args.get(at)));
    }
    if !rest.is_empty() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&rest.join(" "));
    }
    out
}

/// A node as a short piece of HTML, for `console` and string conversion.
pub fn describe_node(document: &stint_dom::Document, key: NodeKey) -> String {
    use stint_dom::NodeKind;
    match document.kind(key) {
        Some(NodeKind::Element) => {
            let mut out = format!("<{}", document.local_name(key).map_or("", |name| &**name));
            for attribute in document.attributes(key) {
                out.push(' ');
                out.push_str(&attribute.name.local);
                out.push_str("=\"");
                out.push_str(&attribute.value);
                out.push('"');
            }
            out.push('>');
            out
        }
        Some(NodeKind::Text) => {
            format!("#text {:?}", document.data(key).unwrap_or_default())
        }
        Some(NodeKind::Comment) => {
            format!("<!--{}-->", document.data(key).unwrap_or_default())
        }
        Some(NodeKind::Document) => "[object HTMLDocument]".to_owned(),
        _ => "[object Node]".to_owned(),
    }
}
