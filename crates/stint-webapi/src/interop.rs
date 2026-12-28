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
    FunctionCallbackArguments, Global, Local, PinScope, PropertyCallbackArguments, ReturnValue,
    Value,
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

/// The isolate slot the native functions read: one world per isolate.
pub type Slot = RefCell<World>;

/// The exception is already on its way to JavaScript.
#[derive(Debug)]
pub struct Thrown;

/// A method call, as V8 hands it over.
pub type Args<'s> = FunctionCallbackArguments<'s>;
/// An accessor call, as V8 hands it over.
pub type PropArgs<'s> = PropertyCallbackArguments<'s>;
/// What a native function answers with.
pub type Rv<'s> = ReturnValue<'s, Value>;

/// Borrow the world.
pub fn world<'a>(scope: &'a PinScope<'_, '_, ()>) -> Ref<'a, World> {
    scope
        .get_slot::<Slot>()
        .expect("the realm's world")
        .borrow()
}

/// Borrow the world, to change it.
pub fn world_mut<'a>(scope: &'a PinScope<'_, '_, ()>) -> RefMut<'a, World> {
    scope
        .get_slot::<Slot>()
        .expect("the realm's world")
        .borrow_mut()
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

/// The window, as JavaScript sees it.
pub fn window<'s>(scope: &PinScope<'s, '_>) -> Local<'s, v8::Object> {
    scope.get_current_context().global(scope)
}

/// The prototype of `interface`.
pub fn prototype(scope: &PinScope<'_, '_, ()>, interface: Interface) -> Option<Global<v8::Object>> {
    world(scope)
        .interfaces()
        .map(|set| set.prototype(interface))
}

// ---- Wrapper keys ----

/// Store what a wrapper wraps.
pub fn store(
    wrapper: Local<'_, v8::Object>,
    scope: &PinScope<'_, '_, ()>,
    tag: u32,
    key: NodeKey,
) -> bool {
    let index =
        wrapper.set_internal_field(0, v8::Integer::new_from_unsigned(scope, key.index).cast());
    let generation = wrapper.set_internal_field(
        1,
        v8::Integer::new_from_unsigned(scope, key.generation).cast(),
    );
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

fn alive(scope: &PinScope<'_, '_, ()>, key: NodeKey) -> bool {
    world(scope).with_document(|document| document.contains(key))
}

/// The node a wrapper wraps, if the document still has it.
pub fn node_of(scope: &PinScope<'_, '_>, wrapper: Local<'_, v8::Object>) -> Option<NodeKey> {
    let (tag, key) = load(wrapper, scope)?;
    (tag == NODE && alive(scope, key)).then_some(key)
}

/// What a wrapper of any kind wraps, if what it wraps is still there.
pub fn tagged_of(scope: &PinScope<'_, '_>, wrapper: Local<'_, v8::Object>) -> Option<Tagged> {
    let tagged = load(wrapper, scope)?;
    live(scope, tagged).then_some(tagged)
}

/// Whether what a wrapper wraps still exists: the event, the platform
/// object, or the node.
fn live(scope: &PinScope<'_, '_>, (tag, key): Tagged) -> bool {
    match tag {
        EVENT => world(scope).event(key).is_some(),
        PLATFORM => world(scope).platform_objects.get(key).is_some(),
        NODE => alive(scope, key),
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

/// Where events go: the node the method was called on, or else the window,
/// which is where `addEventListener` lands when called bare.
pub fn this_target<'s>(scope: &PinScope<'s, '_>, args: &Args<'s>) -> Result<Target, Thrown> {
    Ok(node_of(scope, args.this()).map_or(Target::Window, Target::Node))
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

/// A function, or an object whose `handleEvent` is one, as listeners may
/// be either. An object comes back bound to itself. `None` for a missing,
/// `null` or `undefined` argument.
pub fn optional_listener_arg<'s>(
    scope: &mut PinScope<'s, '_>,
    args: &Args<'s>,
    index: i32,
) -> Result<Option<Global<v8::Function>>, Thrown> {
    listener_value(scope, args.get(index))
}

/// A function, or an object whose `handleEvent` is one, as listeners may be
/// either. An object comes back bound to itself. `None` for `null` or
/// `undefined`.
pub fn listener_value<'s>(
    scope: &mut PinScope<'s, '_>,
    value: Local<'_, Value>,
) -> Result<Option<Global<v8::Function>>, Thrown> {
    if value.is_null_or_undefined() {
        return Ok(None);
    }
    if value.is_function() {
        let function = value.to_object(scope).ok_or(Thrown)?.cast::<v8::Function>();
        return Ok(Some(Global::new(scope, function)));
    }
    let listener =
        object_of(scope, value).ok_or_else(|| throw(scope, "the listener is not a function"))?;
    let handle = listener
        .get(scope, name(scope, "handleEvent").cast())
        .ok_or(Thrown)?;
    if !handle.is_function() {
        return Err(throw(scope, "the listener has no handleEvent"));
    }
    let handle = handle
        .to_object(scope)
        .ok_or(Thrown)?
        .cast::<v8::Function>();
    let bind = handle
        .get(scope, name(scope, "bind").cast())
        .ok_or(Thrown)?
        .to_object(scope)
        .ok_or(Thrown)?
        .cast::<v8::Function>();
    let bound = bind
        .call(scope, handle.cast(), &[listener.cast()])
        .ok_or(Thrown)?;
    Ok(Some(Global::new(
        scope,
        bound.to_object(scope).ok_or(Thrown)?.cast::<v8::Function>(),
    )))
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
        && tag == EVENT
        && world(scope).event(key).is_some()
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
    if let Some(wrapper) = WrapperTable::<Tagged>::get(scope, (tag, key)) {
        return Some(wrapper);
    }
    let (template, prototype) = {
        let world = world(scope);
        let set = world.interfaces()?;
        (set.instance(interface), set.prototype(interface))
    };
    let wrapper = instance(scope, &template)?;
    if !store(wrapper, scope, tag, key) {
        return None;
    }
    if tag == EVENT {
        // Events are made from the plain template, so their prototype is
        // set by hand.
        wrapper.set_prototype(scope, local(scope, &prototype).cast())?;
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
/// Whether it returned `false`, which is how an `on*` handler says no.
pub fn call_listener<'s>(
    scope: &mut PinScope<'s, '_>,
    function: &Global<v8::Function>,
    this: Local<'s, Value>,
    args: &[Local<'s, Value>],
) -> Result<bool, JsError> {
    v8::tc_scope!(let tc, scope);
    match call(tc, function, this, args) {
        Some(value) => Ok(value.is_false()),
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
