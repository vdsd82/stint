//! What the generated bindings need: the scope a native function runs in,
//! the conversions between JavaScript and Rust, and the ways onto a
//! template that make a member look to scripts the way a browser's does.
//!
//! A native function is given a [`Cx`]: the scope, with the world behind
//! it. It borrows the world only for as long as it reads or changes the
//! document, and never across a call into JavaScript.

use std::cell::{Ref, RefMut};

use stint_dom::{Document, NodeKey};
use v8::{FunctionCallback, FunctionTemplate, Local, MapFnTo, PinScope, PropertyAttribute, Value};

use crate::builder::Templates;
use stint_js::wrappers::WrapperTable;

use crate::interop::{self, Args, Rv, Tagged};
use crate::world::{Interface, Target, World};

pub use crate::interop::Thrown;

// ---- Where a native function runs ----

/// The scope a native function runs in, with the world behind it.
pub struct Cx<'a, 's, 'i> {
    pub(crate) scope: &'a mut PinScope<'s, 'i>,
}

impl<'a, 's, 'i> Cx<'a, 's, 'i> {
    /// A native function's view of `scope`, for the property handlers
    /// that answer indices and names.
    pub(crate) fn new(scope: &'a mut PinScope<'s, 'i>) -> Self {
        Self { scope }
    }

    /// The scope, to call JavaScript with. Nothing borrowed from the world
    /// may outlive the call: a listener can change anything.
    pub fn scope_mut(&mut self) -> &mut PinScope<'s, 'i> {
        self.scope
    }

    /// The scope, to read JavaScript with.
    pub fn scope(&self) -> &PinScope<'s, 'i> {
        self.scope
    }

    /// The world, to read. A borrow of it does not keep `cx` from
    /// throwing.
    pub fn world(&self) -> Ref<'_, World> {
        interop::world(self.scope)
    }

    /// The world, to change. A borrow of it does not keep `cx` from
    /// throwing.
    pub fn world_mut(&self) -> RefMut<'_, World> {
        interop::world_mut(self.scope)
    }

    /// Read the document with the scope beside it, to build a value from
    /// what was read without copying it.
    pub fn read<R>(&mut self, read: impl FnOnce(&PinScope<'s, 'i, ()>, &Document) -> R) -> R {
        let world = interop::world(self.scope);
        world.with_document(|document| read(self.scope, document))
    }

    /// Change the document.
    pub fn change<R>(&mut self, change: impl FnOnce(&mut Document) -> R) -> R {
        interop::change(self.scope, change)
    }

    /// Throw a `SyntaxError`.
    pub fn syntax_error(&self, message: impl AsRef<str>) -> Thrown {
        interop::syntax_error(self.scope, message)
    }

    /// Throw a `TypeError`.
    pub fn throw(&self, message: impl AsRef<str>) -> Thrown {
        interop::throw(self.scope, message)
    }

    /// Throw the `DOMException` a DOM failure is: `IndexSizeError` and
    /// the rest, by name.
    pub fn error(&self, name: &str, message: impl AsRef<str>) -> Thrown {
        crate::dom_exception::throw(self.scope, name, message)
    }
}

/// Run the body of a member of a node interface for the node it was called
/// on. V8 has already refused a receiver that is not the interface's,
/// through the member's signature.
pub fn node_method<'s, 'i, R: ToJs<'s>>(
    scope: &mut PinScope<'s, 'i>,
    args: &Args<'s>,
    rv: &mut Rv<'s>,
    body: impl FnOnce(&mut Cx<'_, 's, 'i>, NodeKey) -> Result<R, Thrown>,
) {
    let found = interop::tagged_of(scope, args.this())
        .filter(|(tag, _)| interop::kind_of(*tag) == interop::NODE);
    let Some((tag, this)) = found else {
        return;
    };
    // A node of another frame is read and changed in its own document.
    interop::in_realm(scope, interop::realm_of(tag), |scope| {
        let mut cx = Cx::new(scope);
        let result = body(&mut cx, this);
        answer(&mut cx, rv, result);
    });
}

/// The same for a member of an event interface: the key of the event it
/// was called on. V8 has already refused a receiver that is not the
/// interface's; what it wraps must still be an event the realm keeps.
pub fn event_method<'s, 'i, R: ToJs<'s>>(
    scope: &mut PinScope<'s, 'i>,
    args: &Args<'s>,
    rv: &mut Rv<'s>,
    body: impl FnOnce(&mut Cx<'_, 's, 'i>, NodeKey) -> Result<R, Thrown>,
) {
    let found = interop::tagged_of(scope, args.this())
        .filter(|(tag, _)| interop::kind_of(*tag) == interop::EVENT);
    let Some((tag, this)) = found else {
        interop::illegal(scope);
        return;
    };
    interop::in_realm(scope, interop::realm_of(tag), |scope| {
        let mut cx = Cx::new(scope);
        let result = body(&mut cx, this);
        answer(&mut cx, rv, result);
    });
}

/// The same for a member of an event target that is a node or the window:
/// the receiver says which.
pub fn target_method<'s, 'i, R: ToJs<'s>>(
    scope: &mut PinScope<'s, 'i>,
    args: &Args<'s>,
    rv: &mut Rv<'s>,
    body: impl FnOnce(&mut Cx<'_, 's, 'i>, Target) -> Result<R, Thrown>,
) {
    let node = interop::tagged_of(scope, args.this())
        .filter(|(tag, _)| interop::kind_of(*tag) == interop::NODE);
    match node {
        Some((tag, key)) => {
            interop::in_realm(scope, interop::realm_of(tag), |scope| {
                let mut cx = Cx::new(scope);
                let result = body(&mut cx, Target::Node(key));
                answer(&mut cx, rv, result);
            });
        }
        None => {
            // The window it was called on, which may be another frame's.
            let window = args.this();
            interop::in_owner(scope, window, |scope| {
                let mut cx = Cx::new(scope);
                let result = body(&mut cx, Target::Window);
                answer(&mut cx, rv, result);
            })
        }
    }
}

/// The same for `EventTarget`'s own operations, which what a script made
/// as a target has too, such as an `AbortSignal`: the platform's script
/// answers for those, and is asked by the operation's name.
pub fn made_target_method<'s, 'i, R: ToJs<'s>>(
    scope: &mut PinScope<'s, 'i>,
    args: &Args<'s>,
    rv: &mut Rv<'s>,
    name: &str,
    body: impl FnOnce(&mut Cx<'_, 's, 'i>, Target) -> Result<R, Thrown>,
) {
    let receiver = args.this();
    let node = interop::tagged_of(scope, receiver)
        .filter(|(tag, _)| interop::kind_of(*tag) == interop::NODE)
        .map(|(tag, key)| (interop::realm_of(tag), Target::Node(key)));
    let native =
        node.or_else(|| interop::window_of(scope, receiver).map(|of| (of, Target::Window)));
    if let Some((of, target)) = native {
        return interop::in_realm(scope, of, |scope| {
            let mut cx = Cx::new(scope);
            let result = body(&mut cx, target);
            answer(&mut cx, rv, result);
        });
    }
    interop::in_owner(scope, receiver, |scope| {
        let Some(targets) = interop::world(scope).made_targets() else {
            interop::illegal(scope);
            return;
        };
        let mut passed = vec![interop::string(scope, name), receiver.cast()];
        passed.extend((0..args.length()).map(|index| args.get(index)));
        let targets = Local::new(scope, &targets);
        // What it throws is the answer.
        if let Some(value) = targets.call(scope, interop::undefined(scope), &passed) {
            rv.set(value);
        }
    });
}

/// The same for a member of an interface whose instances the realm keeps:
/// the key of the object it was called on.
pub fn object_method<'s, 'i, R: ToJs<'s>>(
    scope: &mut PinScope<'s, 'i>,
    args: &Args<'s>,
    rv: &mut Rv<'s>,
    body: impl FnOnce(&mut Cx<'_, 's, 'i>, NodeKey) -> Result<R, Thrown>,
) {
    let found = interop::tagged_of(scope, args.this())
        .filter(|(tag, _)| interop::kind_of(*tag) == interop::PLATFORM);
    let Some((tag, this)) = found else {
        return;
    };
    interop::in_realm(scope, interop::realm_of(tag), |scope| {
        let mut cx = Cx::new(scope);
        let result = body(&mut cx, this);
        answer(&mut cx, rv, result);
    });
}

/// The same for a static operation, which has no receiver to find.
pub fn function<'s, 'i, R: ToJs<'s>>(
    scope: &mut PinScope<'s, 'i>,
    _args: &Args<'s>,
    rv: &mut Rv<'s>,
    body: impl FnOnce(&mut Cx<'_, 's, 'i>) -> Result<R, Thrown>,
) {
    let mut cx = Cx { scope };
    let result = body(&mut cx);
    answer(&mut cx, rv, result);
}

/// Build an instance of `interface`: run the constructor's body for the
/// key of the new object, and make the object under construction wrap it.
pub fn construct<'s, 'i>(
    scope: &mut PinScope<'s, 'i>,
    args: &Args<'s>,
    rv: &mut Rv<'s>,
    interface: Interface,
    body: impl FnOnce(&mut Cx<'_, 's, 'i>) -> Result<NodeKey, Thrown>,
) {
    made(scope, args, rv, interface, interop::PLATFORM, body);
}

/// Build a node of `interface`: run the constructor's body for the key of
/// the new node, and make the object under construction wrap it.
pub fn construct_node<'s, 'i>(
    scope: &mut PinScope<'s, 'i>,
    args: &Args<'s>,
    rv: &mut Rv<'s>,
    interface: Interface,
    body: impl FnOnce(&mut Cx<'_, 's, 'i>) -> Result<NodeKey, Thrown>,
) {
    made(scope, args, rv, interface, interop::NODE, body);
}

/// Build an event of `interface`: run the constructor's body for the key
/// of the new event, and make the object under construction wrap it.
pub fn construct_event<'s, 'i>(
    scope: &mut PinScope<'s, 'i>,
    args: &Args<'s>,
    rv: &mut Rv<'s>,
    interface: Interface,
    body: impl FnOnce(&mut Cx<'_, 's, 'i>) -> Result<NodeKey, Thrown>,
) {
    made(scope, args, rv, interface, interop::EVENT, body);
}

fn made<'s, 'i>(
    scope: &mut PinScope<'s, 'i>,
    args: &Args<'s>,
    rv: &mut Rv<'s>,
    interface: Interface,
    tag: u32,
    body: impl FnOnce(&mut Cx<'_, 's, 'i>) -> Result<NodeKey, Thrown>,
) {
    let mut cx = Cx::new(scope);
    if !args.is_construct_call() {
        let name = interface.name();
        cx.throw(format!(
            "Failed to construct '{name}': Please use the 'new' operator, this DOM object constructor cannot be called as a function."
        ));
        return;
    }
    let Ok(key) = body(&mut cx) else {
        return;
    };
    let this = args.this();
    if !interop::store(this, cx.scope_mut(), tag, key) {
        cx.throw(format!("could not build a {name}", name = interface.name()));
        return;
    }
    let full = interop::tagged(cx.scope(), tag);
    WrapperTable::<Tagged>::track(cx.scope_mut(), (full, key), this);
    rv.set(this.cast());
}

/// Hand a body's result to JavaScript: the value, or nothing when the
/// exception is already on its way.
fn answer<'s, R: ToJs<'s>>(cx: &mut Cx<'_, 's, '_>, rv: &mut Rv<'s>, result: Result<R, Thrown>) {
    let Ok(value) = result else {
        return;
    };
    if let Ok(value) = value.to_js(cx) {
        rv.set(value);
    }
}

// ---- Results ----

/// A value JavaScript already has, to pass on as it is.
#[derive(Clone, Copy, Debug)]
pub struct Js<'s>(pub Local<'s, Value>);

/// What a native function can answer with.
pub trait ToJs<'s> {
    /// The value as JavaScript sees it.
    fn to_js(&self, cx: &mut Cx<'_, 's, '_>) -> Result<Local<'s, Value>, Thrown>;
}

impl<'s> ToJs<'s> for () {
    fn to_js(&self, cx: &mut Cx<'_, 's, '_>) -> Result<Local<'s, Value>, Thrown> {
        Ok(interop::undefined(cx.scope_mut()))
    }
}

impl<'s> ToJs<'s> for bool {
    fn to_js(&self, cx: &mut Cx<'_, 's, '_>) -> Result<Local<'s, Value>, Thrown> {
        Ok(interop::boolean(cx.scope_mut(), *self))
    }
}

impl<'s> ToJs<'s> for String {
    fn to_js(&self, cx: &mut Cx<'_, 's, '_>) -> Result<Local<'s, Value>, Thrown> {
        Ok(interop::string(cx.scope_mut(), self))
    }
}

impl<'s> ToJs<'s> for &str {
    fn to_js(&self, cx: &mut Cx<'_, 's, '_>) -> Result<Local<'s, Value>, Thrown> {
        Ok(interop::string(cx.scope_mut(), self))
    }
}

macro_rules! number_to_js {
    ($($type:ty),*) => {
        $(
            impl<'s> ToJs<'s> for $type {
                fn to_js(&self, cx: &mut Cx<'_, 's, '_>) -> Result<Local<'s, Value>, Thrown> {
                    Ok(interop::number(cx.scope_mut(), *self as f64))
                }
            }
        )*
    };
}

number_to_js!(i8, u8, i16, u16, i32, u32, i64, u64, f32, f64);

impl<'s, T: ToJs<'s>> ToJs<'s> for Option<T> {
    fn to_js(&self, cx: &mut Cx<'_, 's, '_>) -> Result<Local<'s, Value>, Thrown> {
        match self {
            Some(value) => value.to_js(cx),
            None => Ok(interop::null(cx.scope_mut())),
        }
    }
}

impl<'s> ToJs<'s> for NodeKey {
    fn to_js(&self, cx: &mut Cx<'_, 's, '_>) -> Result<Local<'s, Value>, Thrown> {
        interop::wrap_node(cx.scope_mut(), *self)
            .map(Local::cast)
            .ok_or_else(|| interop::illegal(cx.scope_mut()))
    }
}

/// An instance of an interface the realm keeps, on its way back to
/// JavaScript.
#[derive(Clone, Copy, Debug)]
pub struct Platform {
    pub interface: Interface,
    pub key: NodeKey,
}

/// An event target on its way back to JavaScript: the window, or a node's
/// wrapper.
impl<'s> ToJs<'s> for Target {
    fn to_js(&self, cx: &mut Cx<'_, 's, '_>) -> Result<Local<'s, Value>, Thrown> {
        interop::wrap_target(cx.scope_mut(), *self)
            .map(Local::cast)
            .ok_or_else(|| interop::illegal(cx.scope_mut()))
    }
}

impl<'s> ToJs<'s> for Platform {
    fn to_js(&self, cx: &mut Cx<'_, 's, '_>) -> Result<Local<'s, Value>, Thrown> {
        interop::wrap_platform(cx.scope_mut(), self.key, self.interface)
            .map(Local::cast)
            .ok_or_else(|| interop::illegal(cx.scope_mut()))
    }
}

impl<'s, T: ToJs<'s>> ToJs<'s> for Vec<T> {
    fn to_js(&self, cx: &mut Cx<'_, 's, '_>) -> Result<Local<'s, Value>, Thrown> {
        let mut values = Vec::with_capacity(self.len());
        for item in self {
            values.push(item.to_js(cx)?);
        }
        Ok(interop::array(cx.scope_mut(), values).cast())
    }
}

impl<'s> ToJs<'s> for Js<'s> {
    fn to_js(&self, _cx: &mut Cx<'_, 's, '_>) -> Result<Local<'s, Value>, Thrown> {
        Ok(self.0)
    }
}

// ---- Arguments ----

/// How many arguments a call brought.
pub fn given(args: &Args<'_>) -> usize {
    args.length().max(0) as usize
}

/// Refuse a call with too few arguments, as a browser words it.
pub fn require(
    cx: &mut Cx<'_, '_, '_>,
    args: &Args<'_>,
    needed: usize,
    operation: &str,
    interface: &str,
) -> Result<(), Thrown> {
    let given = given(args);
    if given < needed {
        return Err(missing(cx, operation, interface, needed, given));
    }
    Ok(())
}

/// The exception for a call with too few arguments, or with more than any
/// overload of the operation takes.
pub fn missing(
    cx: &mut Cx<'_, '_, '_>,
    operation: &str,
    interface: &str,
    needed: usize,
    given: usize,
) -> Thrown {
    let plural = if needed == 1 { "" } else { "s" };
    cx.throw(format!(
        "Failed to execute '{operation}' on '{interface}': {needed} argument{plural} required, but only {given} present."
    ))
}

/// Refuse a construction with too few arguments.
pub fn require_construct(
    cx: &mut Cx<'_, '_, '_>,
    args: &Args<'_>,
    needed: usize,
    interface: &str,
) -> Result<(), Thrown> {
    let given = given(args);
    if given < needed {
        let plural = if needed == 1 { "" } else { "s" };
        return Err(cx.throw(format!(
            "Failed to construct '{interface}': {needed} argument{plural} required, but only {given} present."
        )));
    }
    Ok(())
}

/// An argument that may be missing: `undefined` is nothing.
pub fn optional<'s, T>(
    cx: &mut Cx<'_, 's, '_>,
    value: Local<'s, Value>,
    convert: impl FnOnce(&mut Cx<'_, 's, '_>, Local<'s, Value>) -> Result<T, Thrown>,
) -> Result<Option<T>, Thrown> {
    if value.is_undefined() {
        return Ok(None);
    }
    convert(cx, value).map(Some)
}

/// An argument that may be null: `null` and `undefined` are nothing.
pub fn nullable<'s, T>(
    cx: &mut Cx<'_, 's, '_>,
    value: Local<'s, Value>,
    convert: impl FnOnce(&mut Cx<'_, 's, '_>, Local<'s, Value>) -> Result<T, Thrown>,
) -> Result<Option<T>, Thrown> {
    if value.is_null_or_undefined() {
        return Ok(None);
    }
    convert(cx, value).map(Some)
}

/// The rest of the arguments from `from` on, each converted.
pub fn rest<'s, T>(
    cx: &mut Cx<'_, 's, '_>,
    args: &Args<'s>,
    from: i32,
    mut each: impl FnMut(&mut Cx<'_, 's, '_>, Local<'s, Value>) -> Result<T, Thrown>,
) -> Result<Vec<T>, Thrown> {
    let mut out = Vec::new();
    for index in from..args.length() {
        let value = args.get(index);
        out.push(each(cx, value)?);
    }
    Ok(out)
}

/// A `sequence<T>`: what JavaScript's iteration yields, each converted.
/// What is not iterable is a `TypeError`, as it is for a browser.
pub fn sequence<'s, T>(
    cx: &mut Cx<'_, 's, '_>,
    value: Local<'s, Value>,
    mut each: impl FnMut(&mut Cx<'_, 's, '_>, Local<'s, Value>) -> Result<T, Thrown>,
) -> Result<Vec<T>, Thrown> {
    let items = interop::collect_iterable(cx.scope_mut(), value).ok_or(Thrown)?;
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        out.push(each(cx, item)?);
    }
    Ok(out)
}

/// A `DOMString`: JavaScript's `ToString`. A `Symbol` is refused, as
/// JavaScript refuses it.
pub fn dom_string(cx: &mut Cx<'_, '_, '_>, value: Local<'_, Value>) -> Result<String, Thrown> {
    interop::to_string(cx.scope_mut(), value)
}

/// A `DOMString` that has `null` mean the empty string.
pub fn null_to_empty_string(
    cx: &mut Cx<'_, '_, '_>,
    value: Local<'_, Value>,
) -> Result<String, Thrown> {
    if value.is_null() {
        return Ok(String::new());
    }
    dom_string(cx, value)
}

/// An empty array: the `[]` a sequence argument defaults to when the
/// native function reads the sequence itself.
pub fn empty_array<'s>(cx: &mut Cx<'_, 's, '_>) -> Local<'s, v8::Array> {
    interop::array(cx.scope_mut(), [] as [Local<'s, Value>; 0])
}

/// A new plain object: the `{}` a dictionary argument defaults to.
pub fn object<'s>(cx: &mut Cx<'_, 's, '_>) -> Local<'s, v8::Object> {
    interop::object(cx.scope_mut())
}

/// An enumeration: one of `values`, as a string.
pub fn enumeration<'s>(
    cx: &mut Cx<'_, 's, '_>,
    value: Local<'s, Value>,
    values: &[&str],
    type_: &str,
    of: Of<'_>,
) -> Result<String, Thrown> {
    let text = dom_string(cx, value)?;
    if values.contains(&text.as_str()) {
        return Ok(text);
    }
    let action = match of {
        Of::Argument {
            operation,
            interface,
            ..
        } => format!("execute '{operation}' on '{interface}'"),
        Of::Setter {
            attribute,
            interface,
        } => {
            format!("set the '{attribute}' property on '{interface}'")
        }
    };
    Err(cx.throw(format!(
        "Failed to {action}: The provided value '{text}' is not a valid enum value of type '{type_}'."
    )))
}

/// An event the realm keeps, by key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EventKey(pub NodeKey);

impl<'s> ToJs<'s> for EventKey {
    fn to_js(&self, cx: &mut Cx<'_, 's, '_>) -> Result<Local<'s, Value>, Thrown> {
        interop::wrap_event(cx.scope_mut(), self.0)
            .map(|wrapper| wrapper.cast())
            .ok_or(Thrown)
    }
}

/// An event of the interface `interface`, or of one that inherits from it.
pub fn event_of<'s>(
    cx: &mut Cx<'_, 's, '_>,
    value: Local<'s, Value>,
    interface: Interface,
    of: Of<'_>,
) -> Result<EventKey, Thrown> {
    let found = interop::object_of(cx.scope_mut(), value)
        .and_then(|wrapper| interop::tagged_of(cx.scope_mut(), wrapper))
        .filter(|(tag, _)| interop::kind_of(*tag) == interop::EVENT)
        .filter(|(tag, _)| !interop::foreign(cx.scope(), *tag))
        .map(|(_, key)| key)
        .filter(|key| inherits(cx.world().event_interface(*key), interface));
    found
        .map(EventKey)
        .ok_or_else(|| cx.throw(of.describe(interface.name())))
}

/// `any`: the value as it is.
pub fn any<'s>(_cx: &mut Cx<'_, 's, '_>, value: Local<'s, Value>) -> Result<Js<'s>, Thrown> {
    Ok(Js(value))
}

/// One of a `(Node or DOMString)` union, as Web IDL tells them apart: a
/// node when the value wraps one, and otherwise the string it comes to.
#[derive(Clone, Debug)]
pub enum NodeOrString {
    Node(NodeKey),
    Text(String),
}

/// A value of a `(Node or DOMString)` union.
pub fn node_or_string(
    cx: &mut Cx<'_, '_, '_>,
    value: Local<'_, Value>,
) -> Result<NodeOrString, Thrown> {
    if let Some(wrapper) = interop::object_of(cx.scope_mut(), value)
        && let Some(key) = interop::node_of(cx.scope_mut(), wrapper)
    {
        return Ok(NodeOrString::Node(key));
    }
    dom_string(cx, value).map(NodeOrString::Text)
}

/// A number, by JavaScript's `ToNumber`.
pub fn number(cx: &mut Cx<'_, '_, '_>, value: Local<'_, Value>) -> Result<f64, Thrown> {
    value.number_value(cx.scope_mut()).ok_or(Thrown)
}

/// Web IDL's `ToNumber`, refusing what a restricted `float` or `double`
/// cannot be.
fn finite(cx: &mut Cx<'_, '_, '_>, value: Local<'_, Value>, type_: &str) -> Result<f64, Thrown> {
    let number = number(cx, value)?;
    if number.is_finite() {
        return Ok(number);
    }
    Err(cx.throw(format!("The provided {type_} value is non-finite.")))
}

/// Web IDL's `ToUint32`: truncate toward zero, then modulo 2³².
fn to_uint32(number: f64) -> u32 {
    if !number.is_finite() || number == 0.0 {
        return 0;
    }
    let truncated = number.trunc() % 4294967296.0;
    if truncated < 0.0 {
        (truncated + 4294967296.0) as u32
    } else {
        truncated as u32
    }
}

/// Web IDL's `ToUint64`.
fn to_uint64(number: f64) -> u64 {
    if !number.is_finite() || number == 0.0 {
        return 0;
    }
    let truncated = number.trunc() % 18446744073709551616.0;
    if truncated < 0.0 {
        (truncated + 18446744073709551616.0) as u64
    } else {
        truncated as u64
    }
}

/// An integer a `[EnforceRange]` argument must be inside its type's
/// range, or the conversion is a `TypeError`.
fn enforced(
    cx: &mut Cx<'_, '_, '_>,
    value: Local<'_, Value>,
    type_: &str,
    signed: bool,
    bits: u32,
) -> Result<i128, Thrown> {
    let number = number(cx, value)?;
    let span: i128 = 1 << bits;
    let low = if signed { -span / 2 } else { 0 };
    let high = if signed { span / 2 - 1 } else { span - 1 };
    // Compared against what is just past the top, which is exact.
    if !number.is_finite() || number < low as f64 || number >= (high + 1) as f64 {
        return Err(cx.throw(format!("The provided {type_} value is out of range.")));
    }
    Ok(number.trunc() as i128)
}

/// An integer a `[Clamp]` argument keeps in range.
fn clamped(number: f64, low: f64, high: f64) -> f64 {
    if number.is_nan() {
        0.0
    } else {
        number.clamp(low, high).trunc()
    }
}

/// Every primitive conversion, strict: what a value must be to cross.
macro_rules! conversions {
    ($(($name:ident, $type:ty, $body:expr)),* $(,)?) => {
        $(
            pub fn $name(cx: &mut Cx<'_, '_, '_>, value: Local<'_, Value>) -> Result<$type, Thrown> {
                $body(cx, value)
            }
        )*
    };
}

conversions! {
    (boolean, bool, |cx: &mut Cx<'_, '_, '_>, value: Local<'_, Value>| Ok(value.boolean_value(cx.scope_mut()))),
    (long, i32, |cx, value| Ok(to_uint32(number(cx, value)?) as i32)),
    (unsigned_long, u32, |cx, value| Ok(to_uint32(number(cx, value)?))),
    (long_long, i64, |cx, value| Ok(to_uint64(number(cx, value)?) as i64)),
    (unsigned_long_long, u64, |cx, value| Ok(to_uint64(number(cx, value)?))),
    (short, i16, |cx, value| Ok(to_uint32(number(cx, value)?) as i16)),
    (unsigned_short, u16, |cx, value| Ok(to_uint32(number(cx, value)?) as u16)),
    (byte, i8, |cx, value| Ok(to_uint32(number(cx, value)?) as i8)),
    (octet, u8, |cx, value| Ok(to_uint32(number(cx, value)?) as u8)),
    (double, f64, |cx, value| finite(cx, value, "double")),
    (unrestricted_double, f64, |cx, value| number(cx, value)),
    (float, f32, |cx, value| Ok(finite(cx, value, "float")? as f32)),
    (unrestricted_float, f32, |cx, value| Ok(number(cx, value)? as f32)),
    (enforced_long, i32, |cx, value| Ok(enforced(cx, value, "long", true, 32)? as i32)),
    (enforced_unsigned_long, u32, |cx, value| Ok(enforced(cx, value, "unsigned long", false, 32)? as u32)),
    (enforced_long_long, i64, |cx, value| Ok(enforced(cx, value, "long long", true, 64)? as i64)),
    (enforced_unsigned_long_long, u64, |cx, value| Ok(enforced(cx, value, "unsigned long long", false, 64)? as u64)),
    (enforced_short, i16, |cx, value| Ok(enforced(cx, value, "short", true, 16)? as i16)),
    (enforced_unsigned_short, u16, |cx, value| Ok(enforced(cx, value, "unsigned short", false, 16)? as u16)),
    (enforced_byte, i8, |cx, value| Ok(enforced(cx, value, "byte", true, 8)? as i8)),
    (enforced_octet, u8, |cx, value| Ok(enforced(cx, value, "octet", false, 8)? as u8)),
    (clamped_long, i32, |cx, value| Ok(clamped(number(cx, value)?, i32::MIN as f64, i32::MAX as f64) as i32)),
    (clamped_unsigned_long, u32, |cx, value| Ok(clamped(number(cx, value)?, 0.0, u32::MAX as f64) as u32)),
    (clamped_long_long, i64, |cx, value| Ok(clamped(number(cx, value)?, i64::MIN as f64, i64::MAX as f64) as i64)),
    (clamped_unsigned_long_long, u64, |cx, value| Ok(clamped(number(cx, value)?, 0.0, u64::MAX as f64) as u64)),
    (clamped_short, i16, |cx, value| Ok(clamped(number(cx, value)?, i16::MIN as f64, i16::MAX as f64) as i16)),
    (clamped_unsigned_short, u16, |cx, value| Ok(clamped(number(cx, value)?, 0.0, u16::MAX as f64) as u16)),
    (clamped_byte, i8, |cx, value| Ok(clamped(number(cx, value)?, i8::MIN as f64, i8::MAX as f64) as i8)),
    (clamped_octet, u8, |cx, value| Ok(clamped(number(cx, value)?, 0.0, u8::MAX as f64) as u8)),
}

// ---- Nodes ----

/// Where a value is, for the message when it is of the wrong type.
#[derive(Clone, Copy, Debug)]
pub enum Of<'m> {
    /// Argument `position` of an operation, counted from one.
    Argument {
        operation: &'m str,
        interface: &'m str,
        position: usize,
    },
    /// The value written to an attribute.
    Setter {
        attribute: &'m str,
        interface: &'m str,
    },
}

impl<'m> Of<'m> {
    pub fn argument(operation: &'m str, interface: &'m str, position: usize) -> Self {
        Self::Argument {
            operation,
            interface,
            position,
        }
    }

    pub fn setter(attribute: &'m str, interface: &'m str) -> Self {
        Self::Setter {
            attribute,
            interface,
        }
    }

    /// The message, as a browser words it.
    fn describe(self, type_: &str) -> String {
        match self {
            Self::Argument {
                operation,
                interface,
                position,
            } => format!(
                "Failed to execute '{operation}' on '{interface}': parameter {position} is not of type '{type_}'."
            ),
            Self::Setter {
                attribute,
                interface,
            } => format!(
                "Failed to set the '{attribute}' property on '{interface}': The provided value is not of type '{type_}'."
            ),
        }
    }
}

/// A node of the interface `interface`, or of one that inherits from it.
pub fn node_of(
    cx: &mut Cx<'_, '_, '_>,
    value: Local<'_, Value>,
    interface: Interface,
    of: Of<'_>,
) -> Result<NodeKey, Thrown> {
    match node_value(cx, value, interface) {
        Some(key) => Ok(key),
        None => Err(cx.throw(of.describe(interface.name()))),
    }
}

/// The node a value wraps, when it is one the document still has, of a
/// kind the interface covers.
fn node_value(
    cx: &mut Cx<'_, '_, '_>,
    value: Local<'_, Value>,
    interface: Interface,
) -> Option<NodeKey> {
    let wrapper = interop::object_of(cx.scope_mut(), value)?;
    let (tag, key) = interop::tagged_of(cx.scope_mut(), wrapper)?;
    // A node of another frame is not an argument this frame's document takes.
    if interop::kind_of(tag) != interop::NODE || interop::foreign(cx.scope(), tag) {
        return None;
    }
    let kind = cx
        .world()
        .with_document(|document| Interface::for_node(document, key))?;
    inherits(kind, interface).then_some(key)
}

/// An instance of the interface `interface`, or of one that inherits
/// from it.
pub fn platform(
    cx: &mut Cx<'_, '_, '_>,
    value: Local<'_, Value>,
    interface: Interface,
) -> Result<Platform, Thrown> {
    let found = platform_value(cx, value, interface);
    match found {
        Some(key) => Ok(Platform { interface, key }),
        None => Err(cx.throw(format!(
            "The provided value is not of type '{}'.",
            interface.name()
        ))),
    }
}

/// The key a value wraps, when it is a live platform object of a kind the
/// interface covers.
fn platform_value(
    cx: &mut Cx<'_, '_, '_>,
    value: Local<'_, Value>,
    interface: Interface,
) -> Option<NodeKey> {
    let wrapper = interop::object_of(cx.scope_mut(), value)?;
    let (tag, key) = interop::tagged_of(cx.scope_mut(), wrapper)?;
    if interop::kind_of(tag) != interop::PLATFORM || interop::foreign(cx.scope(), tag) {
        return None;
    }
    let kind = cx.world().platform_objects.get(key)?.interface();
    inherits(kind, interface).then_some(key)
}

/// Whether `interface` is `ancestor` or descends from it.
fn inherits(mut interface: Interface, ancestor: Interface) -> bool {
    loop {
        if interface == ancestor {
            return true;
        }
        let Some(parent) = interface.parent() else {
            return false;
        };
        interface = parent;
    }
}

// ---- Onto a template, or the prototype it makes ----

/// Add an operation to the interface's prototype, before any template is
/// a function: a function with its name and its length, which V8 lets run
/// only on the interface's own instances.
pub fn method<'s>(
    scope: &PinScope<'s, '_, ()>,
    interface: Local<'s, FunctionTemplate>,
    name: &str,
    length: u32,
    callback: impl MapFnTo<FunctionCallback>,
) {
    let signature = v8::Signature::new(scope, interface);
    let function = v8::FunctionTemplate::builder(callback)
        .length(length as i32)
        .signature(signature)
        .build(scope);
    function.set_class_name(interop::text(scope, name));
    // As in a browser, an interface's members are enumerable.
    interface
        .prototype_template(scope)
        .set(interop::name(scope, name), function.cast());
}

/// The same for one that answers for more than the interface's own
/// instances, and refuses a receiver itself: see [`made_target_method`].
pub fn open_method<'s>(
    scope: &PinScope<'s, '_, ()>,
    interface: Local<'s, FunctionTemplate>,
    name: &str,
    length: u32,
    callback: impl MapFnTo<FunctionCallback>,
) {
    let function = v8::FunctionTemplate::builder(callback)
        .length(length as i32)
        .build(scope);
    function.set_class_name(interop::text(scope, name));
    interface
        .prototype_template(scope)
        .set(interop::name(scope, name), function.cast());
}

/// Declare an attribute on the interface's prototype the way a browser
/// does: an accessor whose getter and setter are functions, so that
/// `getOwnPropertyDescriptor` shows them and a read with no node to
/// answer for throws. Before any template is a function, so that V8 makes
/// those two only when a script first asks: there are hundreds.
pub fn attribute<'s>(
    scope: &PinScope<'s, '_, ()>,
    interface: Local<'s, FunctionTemplate>,
    name: &str,
    getter: impl MapFnTo<FunctionCallback>,
    setter: impl MapFnTo<FunctionCallback>,
) {
    let get = member_function(scope, interface, &format!("get {name}"), 0, getter);
    let set = member_function(scope, interface, &format!("set {name}"), 1, setter);
    // An accessor is enumerable and may be defined again, as a
    // browser's are.
    interface.prototype_template(scope).set_accessor_property(
        interop::name(scope, name),
        Some(get),
        Some(set),
        PropertyAttribute::NONE,
    );
}

/// Make an operation that is not on the prototype: see
/// [`crate::builder::Kept`].
pub fn kept_method<'s>(
    scope: &PinScope<'s, '_, ()>,
    templates: &Templates<'_>,
    interface: Local<'s, FunctionTemplate>,
    name: &'static str,
    length: u32,
    callback: impl MapFnTo<FunctionCallback>,
) {
    templates.keep(crate::builder::Kept {
        name,
        get: v8::Global::new(
            scope,
            member_function(scope, interface, name, length, callback),
        ),
        set: None,
    });
}

/// The same for an attribute.
pub fn kept_attribute<'s>(
    scope: &PinScope<'s, '_, ()>,
    templates: &Templates<'_>,
    interface: Local<'s, FunctionTemplate>,
    name: &'static str,
    getter: impl MapFnTo<FunctionCallback>,
    setter: impl MapFnTo<FunctionCallback>,
) {
    templates.keep(crate::builder::Kept {
        name,
        get: v8::Global::new(
            scope,
            member_function(scope, interface, &format!("get {name}"), 0, getter),
        ),
        set: Some(v8::Global::new(
            scope,
            member_function(scope, interface, &format!("set {name}"), 1, setter),
        )),
    });
}

/// The same, read-only: a browser reports that as having no setter.
pub fn readonly_attribute<'s>(
    scope: &PinScope<'s, '_, ()>,
    interface: Local<'s, FunctionTemplate>,
    name: &str,
    getter: impl MapFnTo<FunctionCallback>,
) {
    let get = member_function(scope, interface, &format!("get {name}"), 0, getter);
    interface.prototype_template(scope).set_accessor_property(
        interop::name(scope, name),
        Some(get),
        None,
        PropertyAttribute::NONE,
    );
}

/// Put a constant on the interface's constructor and its prototype,
/// before any template is a function.
pub fn constant<'s>(
    scope: &PinScope<'s, '_, ()>,
    interface: Local<'s, FunctionTemplate>,
    name: &str,
    value: i64,
) {
    let number = if (0..=i64::from(u32::MAX)).contains(&value) {
        v8::Integer::new_from_unsigned(scope, value as u32)
    } else {
        v8::Integer::new(scope, value as i32)
    };
    let name = interop::name(scope, name);
    let fixed = || PropertyAttribute::READ_ONLY | PropertyAttribute::DONT_DELETE;
    interface.set_with_attr(name, number.cast(), fixed());
    interface
        .prototype_template(scope)
        .set_with_attr(name, number.cast(), fixed());
}

/// Put a static operation on the interface's constructor: a function
/// with its name and its length. Once every template is a function.
pub fn static_method<'s>(
    scope: &PinScope<'s, '_>,
    templates: &Templates<'_>,
    interface: Interface,
    name: &str,
    length: u32,
    callback: impl MapFnTo<FunctionCallback>,
) {
    let Some(constructor) = templates.get(interface).get_function(scope) else {
        return;
    };
    let function = v8::FunctionTemplate::builder(callback)
        .length(length as i32)
        .build(scope);
    function.set_class_name(interop::text(scope, name));
    let function = function
        .get_function(scope)
        .expect("a function template makes a function");
    let _ = constructor.define_own_property(
        scope,
        interop::name(scope, name),
        function.cast(),
        PropertyAttribute::NONE,
    );
}

/// Put one of `Array.prototype`'s iteration methods on the interface's
/// prototype. Web IDL gives an iterable interface the built-ins
/// themselves, and they are generic over anything with a `length`.
pub fn array_method<'s>(
    scope: &PinScope<'s, '_>,
    templates: &Templates<'_>,
    interface: Interface,
    name: &str,
) {
    let Some(prototype) = prototype(scope, templates, interface) else {
        return;
    };
    let array = interop::window(scope)
        .get(scope, interop::name(scope, "Array").cast())
        .and_then(|array| array.to_object(scope))
        .and_then(|array| array.get(scope, interop::name(scope, "prototype").cast()))
        .and_then(|prototype| prototype.to_object(scope));
    let Some(array) = array else {
        return;
    };
    // The one a symbol names is hidden, as every such member is.
    let (key, attributes) = if name == "@@iterator" {
        let key = v8::Symbol::get_iterator(scope).cast::<v8::Name>();
        (key, PropertyAttribute::DONT_ENUM)
    } else {
        (interop::name(scope, name), PropertyAttribute::NONE)
    };
    let method = array
        .get(scope, key.cast())
        .filter(|method| method.is_function());
    if let Some(method) = method {
        let _ = prototype.define_own_property(scope, key, method, attributes);
    }
}

/// The prototype object of `interface`, once its template is a function.
fn prototype<'s>(
    scope: &PinScope<'s, '_>,
    templates: &Templates<'_>,
    interface: Interface,
) -> Option<Local<'s, v8::Object>> {
    let function = templates.get(interface).get_function(scope)?;
    function
        .get(scope, interop::name(scope, "prototype").cast())
        .and_then(|prototype| prototype.to_object(scope))
}

/// The template of a function for a member, with its length and its name,
/// under a signature that makes V8 refuse a receiver that is not the
/// interface's, with an `Illegal invocation` `TypeError`.
fn member_function<'s>(
    scope: &PinScope<'s, '_, ()>,
    interface: Local<'s, FunctionTemplate>,
    name: &str,
    length: u32,
    callback: impl MapFnTo<FunctionCallback>,
) -> Local<'s, FunctionTemplate> {
    let template = v8::FunctionTemplate::builder(callback)
        .length(length as i32)
        .signature(v8::Signature::new(scope, interface))
        .build(scope);
    template.set_class_name(interop::text(scope, name));
    template
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integers_wrap_as_web_idl_says() {
        assert_eq!(to_uint32(-1.0), u32::MAX);
        assert_eq!(to_uint32(4294967296.0 + 5.0), 5);
        assert_eq!(to_uint32(4294967295.9), 4_294_967_295);
        assert_eq!(to_uint32(f64::NAN), 0);
        assert_eq!(to_uint32(f64::INFINITY), 0);
        assert_eq!(to_uint32(-0.9), 0);
        assert_eq!(to_uint32(-1.9), u32::MAX);
        assert_eq!(to_uint32(2.5) as i32, 2);
        assert_eq!(to_uint32(2147483648.0) as i32, i32::MIN);
        assert_eq!(to_uint32(-2147483649.0) as i32, i32::MAX);
        assert_eq!(to_uint64(-1.0), u64::MAX);
        // Past 2^64 a `double` moves in steps of 4096.
        assert_eq!(to_uint64(18446744073709551616.0 + 4096.0), 4096);
        assert_eq!(to_uint64(9.3e18), 9_300_000_000_000_000_000_u64);
        // `short` and `byte` keep the low bits.
        assert_eq!(to_uint32(70000.0) as u16, 4464);
        assert_eq!(to_uint32(-1.0) as u8, 255);
        assert_eq!(to_uint32(128.0) as i8, -128);
    }

    #[test]
    fn clamping_rounds_toward_zero() {
        assert_eq!(clamped(3.9, 0.0, 255.0), 3.0);
        assert_eq!(clamped(-3.9, 0.0, 255.0), 0.0);
        assert_eq!(clamped(300.0, 0.0, 255.0), 255.0);
        assert_eq!(clamped(f64::NAN, 0.0, 255.0), 0.0);
    }

    #[test]
    fn an_interface_inherits_from_its_ancestors() {
        assert!(inherits(Interface::Text, Interface::CharacterData));
        assert!(inherits(Interface::Text, Interface::Node));
        assert!(inherits(Interface::CharacterData, Interface::CharacterData));
        assert!(!inherits(Interface::CharacterData, Interface::Text));
        assert!(!inherits(Interface::Element, Interface::CharacterData));
    }
}
