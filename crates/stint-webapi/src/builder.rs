//! Building a realm's interface templates.
//!
//! Each interface is one `FunctionTemplate`. Its prototype template gets
//! the methods and the accessor descriptors; its instance template gets
//! three internal fields for the wrapper key and, where an interface
//! answers names or indices that are not members, the property handler
//! that answers them. The window is the global object, and its accessors
//! are its own properties, as a browser's are.

use v8::{
    AccessorConfiguration, FunctionTemplate, Local, Object, ObjectTemplate, PinScope,
    PropertyAttribute, ReturnValue, Value,
};

use crate::interop::{self, Args, FIELDS, PropArgs, Rv};
use crate::world::Interface;

/// Every interface template of a realm, in the order they were built:
/// parents before children.
pub struct Templates<'s> {
    templates: Vec<Local<'s, FunctionTemplate>>,
}

impl<'s> Templates<'s> {
    /// Build them all, empty. [`crate::interfaces::install`] fills them in.
    pub fn build(scope: &PinScope<'s, '_, ()>) -> Self {
        let mut templates: Vec<Option<Local<'s, FunctionTemplate>>> =
            vec![None; Interface::ALL.len()];
        for interface in Interface::ALL {
            let parent = interface
                .parent()
                .map(|parent| templates[parent.index()].expect("parents come first"));
            templates[interface.index()] = Some(bare(scope, interface, parent));
        }
        Self {
            templates: templates.into_iter().map(Option::unwrap).collect(),
        }
    }

    pub fn get(&self, interface: Interface) -> Local<'s, FunctionTemplate> {
        self.templates[interface.index()]
    }

    /// Where the methods go.
    pub fn prototype(
        &self,
        scope: &PinScope<'s, '_, ()>,
        interface: Interface,
    ) -> Local<'s, ObjectTemplate> {
        self.get(interface).prototype_template(scope)
    }

    /// Where the accessors go, and where instances come from.
    pub fn instance(
        &self,
        scope: &PinScope<'s, '_, ()>,
        interface: Interface,
    ) -> Local<'s, ObjectTemplate> {
        self.get(interface).instance_template(scope)
    }
}

/// The constructor of an interface no script may build, as a browser
/// has it: `Illegal constructor`.
fn refuse_construction(
    scope: &mut PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments<'_>,
    _rv: ReturnValue<'_>,
) {
    if args.is_construct_call() {
        interop::throw(scope, "Illegal constructor");
        return;
    }
    let name = args.data().cast::<v8::String>().to_rust_string_lossy(scope);
    interop::throw(
        scope,
        format!(
            "Failed to construct '{name}': Please use the 'new' operator, this DOM object constructor cannot be called as a function."
        ),
    );
}

fn bare<'s>(
    scope: &PinScope<'s, '_, ()>,
    interface: Interface,
    parent: Option<Local<'s, FunctionTemplate>>,
) -> Local<'s, FunctionTemplate> {
    let name = interop::text(scope, interface.name());
    // What the Web IDL describes comes first: its constructors are generated.
    let template = if let Some((callback, length)) = crate::bindings::constructor(interface) {
        v8::FunctionTemplate::builder_raw(callback)
            .length(length as i32)
            .build(scope)
    } else if interface == Interface::DomException {
        // An `Error` in its own right, which the generator does not make.
        crate::dom_exception::constructor_template(scope)
    } else {
        // Not one a script may build. A template with no callback would
        // make an empty instance when a script tried.
        v8::FunctionTemplate::builder(refuse_construction)
            .data(name.cast())
            .build(scope)
    };
    template.set_class_name(name);
    template.read_only_prototype();
    if let Some(parent) = parent {
        template.inherit(parent);
    }
    let instance = template.instance_template(scope);
    instance.set_internal_field_count(FIELDS);
    // A live collection, an element's `attributes` and a list of
    // rectangles answer to `length` and to indices.
    if matches!(
        interface,
        Interface::NodeList
            | Interface::HtmlCollection
            | Interface::NamedNodeMap
            | Interface::DomRectList
    ) {
        crate::collection::decorate(instance);
    }
    // `style`, `dataset` and `classList` answer to names and indices
    // that are not members.
    crate::facets::decorate(interface, instance);
    let prototype = template.prototype_template(scope);
    let tag = v8::Symbol::get_to_string_tag(scope).cast::<v8::Name>();
    prototype.set_with_attr(
        tag,
        interop::text(scope, interface.name()).cast(),
        PropertyAttribute::READ_ONLY | PropertyAttribute::DONT_ENUM,
    );
    template
}

/// The instance template of a form or a select: an element's, that also
/// answers to its fields. It inherits from the element's, whose accessors
/// take no other receiver; whoever makes one gives it its prototype.
pub(crate) fn form_template<'s>(
    scope: &PinScope<'s, '_, ()>,
    templates: &Templates<'s>,
) -> Local<'s, ObjectTemplate> {
    let element = v8::FunctionTemplate::builder(refuse_construction)
        .data(interop::text(scope, "HTMLElement").cast())
        .build(scope);
    element.inherit(templates.get(Interface::HtmlElement));
    let instance = element.instance_template(scope);
    instance.set_internal_field_count(FIELDS);
    crate::element_tag::tag_instance(scope, instance);
    instance.set_named_property_handler(
        v8::NamedPropertyHandlerConfiguration::new()
            .getter(interop::asked(crate::hooks::field))
            // A field comes before the form's own member of that name.
            .flags(v8::PropertyHandlerFlags::ONLY_INTERCEPT_STRINGS),
    );
    instance.set_indexed_property_handler(
        v8::IndexedPropertyHandlerConfiguration::new().getter(interop::item(crate::hooks::item)),
    );
    instance
}

/// Add a method to a prototype. It answers for the window it was called
/// on, which may be another frame's.
pub fn method<'s, F>(
    scope: &PinScope<'s, '_, ()>,
    prototype: Local<'s, ObjectTemplate>,
    name: &str,
    callback: F,
) where
    F: Copy + for<'a, 'b> Fn(&mut PinScope<'a, 'b>, Args<'a>, Rv<'a>),
{
    let function = v8::FunctionTemplate::new(scope, interop::called(callback));
    // As in a browser, an interface's members are not enumerable.
    prototype.set_with_attr(
        interop::name(scope, name),
        function.cast(),
        PropertyAttribute::DONT_ENUM,
    );
}

/// Add a method that says it takes `length` arguments, as the platform's
/// own do: `setTimeout` is of length 1. It answers for the window it was
/// called on, which may be another frame's.
pub fn method_taking<'s, F>(
    scope: &PinScope<'s, '_, ()>,
    prototype: Local<'s, ObjectTemplate>,
    name: &str,
    length: i32,
    callback: F,
) where
    F: Copy + for<'a, 'b> Fn(&mut PinScope<'a, 'b>, Args<'a>, Rv<'a>),
{
    let function = v8::FunctionTemplate::builder(interop::called(callback))
        .length(length)
        .build(scope);
    prototype.set_with_attr(
        interop::name(scope, name),
        function.cast(),
        PropertyAttribute::DONT_ENUM,
    );
}

/// Add a read-and-write accessor to an instance template. Each answers
/// for the window it was read from or written to, which may be another
/// frame's.
pub fn accessor<'s, G, S>(
    scope: &PinScope<'s, '_, ()>,
    instance: Local<'s, ObjectTemplate>,
    name: &str,
    getter: G,
    setter: S,
) where
    G: Copy
        + for<'a, 'b, 'r> Fn(
            &mut PinScope<'a, 'b>,
            Local<'a, v8::Name>,
            PropArgs<'a>,
            ReturnValue<'r, Value>,
        ),
    S: Copy
        + for<'a, 'b, 'r> Fn(
            &mut PinScope<'a, 'b>,
            Local<'a, v8::Name>,
            Local<'a, Value>,
            PropArgs<'a>,
            ReturnValue<'r, ()>,
        ),
{
    instance.set_accessor_with_configuration(
        interop::name(scope, name),
        AccessorConfiguration::new(interop::read(getter))
            .setter(interop::written(setter))
            .property_attribute(PropertyAttribute::DONT_ENUM),
    );
}

/// Add a read-only accessor to an instance template, answering for the
/// window it was read from.
pub fn readonly<'s, G>(
    scope: &PinScope<'s, '_, ()>,
    instance: Local<'s, ObjectTemplate>,
    name: &str,
    getter: G,
) where
    G: Copy
        + for<'a, 'b, 'r> Fn(
            &mut PinScope<'a, 'b>,
            Local<'a, v8::Name>,
            PropArgs<'a>,
            ReturnValue<'r, Value>,
        ),
{
    instance.set_accessor_with_configuration(
        interop::name(scope, name),
        AccessorConfiguration::new(interop::read(getter))
            .property_attribute(PropertyAttribute::READ_ONLY | PropertyAttribute::DONT_ENUM),
    );
}

/// Add a method to an object, answering for the window that keeps it.
pub fn object_method<'s, F>(
    scope: &PinScope<'s, '_>,
    object: Local<'s, Object>,
    name: &str,
    callback: F,
) where
    F: Copy + for<'a, 'b> Fn(&mut PinScope<'a, 'b>, Args<'a>, Rv<'a>),
{
    let function = v8::FunctionTemplate::new(scope, interop::called(callback))
        .get_function(scope)
        .expect("function");
    let _ = object.define_own_property(
        scope,
        interop::name(scope, name),
        function.cast(),
        PropertyAttribute::DONT_ENUM,
    );
}

/// Put a value on a constructor and its prototype as a constant is: not
/// writable, not enumerable, not to be deleted.
pub fn fixed<'s>(
    scope: &PinScope<'s, '_>,
    constructor: Local<'s, v8::Function>,
    name: &str,
    value: Local<'s, v8::Value>,
) {
    let key = interop::name(scope, name);
    // A constant is fixed for good, as in a browser.
    fn attrs() -> PropertyAttribute {
        PropertyAttribute::READ_ONLY | PropertyAttribute::DONT_ENUM | PropertyAttribute::DONT_DELETE
    }
    let _ = constructor.define_own_property(scope, key, value, attrs());
    let prototype = constructor
        .get(scope, interop::name(scope, "prototype").cast())
        .and_then(|prototype| prototype.to_object(scope));
    if let Some(prototype) = prototype {
        let _ = prototype.define_own_property(scope, key, value, attrs());
    }
}
