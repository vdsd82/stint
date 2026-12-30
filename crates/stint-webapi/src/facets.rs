//! What hangs off an element: `style`, `dataset` and `classList`.
//!
//! Each of the three is a platform object ([`crate::platform`]) whose
//! members are generated from the IDL. What no IDL member says is what a
//! script reaches by name or by index: `style.color`, `dataset.x`,
//! `classList[0]`. Those the instance template's property handler
//! answers, here. A name the prototype holds is left to it.

use v8::{
    IndexedPropertyHandlerConfiguration, Intercepted, Local, NamedPropertyHandlerConfiguration,
    ObjectTemplate, PinScope, PropertyCallbackArguments, ReturnValue, Value,
};

use crate::glue::Cx;
use crate::interop::{self, PropArgs, Thrown};
use crate::native::style::{self, Declaration};
use crate::platform::Object as Kept;
use crate::world::Interface;

/// Give the instance template of `interface` what answers the property
/// names or indices that are not members.
pub fn decorate(interface: Interface, template: Local<'_, ObjectTemplate>) {
    match interface {
        Interface::CssStyleDeclaration => {
            named(
                template,
                style_named_get,
                style_named_set,
                style_named_delete,
                style_enumerate,
            );
            // A declaration by its position, as `style[0]`.
            template.set_indexed_property_handler(
                IndexedPropertyHandlerConfiguration::new().getter(interop::item(style_at)),
            );
        }
        Interface::DomStringMap => named(
            template,
            dataset_named_get,
            dataset_named_set,
            dataset_named_delete,
            dataset_enumerate,
        ),
        // `document.login` is the form of that name, after its members.
        Interface::Document | Interface::HtmlDocument => template.set_named_property_handler(
            NamedPropertyHandlerConfiguration::new()
                .getter(interop::asked(crate::hooks::document_named))
                .flags(
                    v8::PropertyHandlerFlags::ONLY_INTERCEPT_STRINGS
                        | v8::PropertyHandlerFlags::NON_MASKING,
                ),
        ),
        // `length` and `value` are members; the tokens are by index.
        Interface::DomTokenList => {
            template.set_indexed_property_handler(
                IndexedPropertyHandlerConfiguration::new()
                    .getter(interop::item(class_list_at))
                    .enumerator(interop::named(class_list_enumerate)),
            );
        }
        _ => {}
    }
}

/// Answer names on `template` through the four callbacks, each in the
/// realm of the element it hangs off.
fn named<G, S, D, E>(
    template: Local<'_, ObjectTemplate>,
    getter: G,
    setter: S,
    deleter: D,
    enumerator: E,
) where
    G: Copy
        + for<'a, 'b, 'r> Fn(
            &mut PinScope<'a, 'b>,
            Local<'a, v8::Name>,
            PropArgs<'a>,
            ReturnValue<'r, Value>,
        ) -> Intercepted,
    S: Copy
        + for<'a, 'b, 'r> Fn(
            &mut PinScope<'a, 'b>,
            Local<'a, v8::Name>,
            Local<'a, Value>,
            PropArgs<'a>,
            ReturnValue<'r, v8::Boolean>,
        ) -> Intercepted,
    D: Copy
        + for<'a, 'b, 'r> Fn(
            &mut PinScope<'a, 'b>,
            Local<'a, v8::Name>,
            PropArgs<'a>,
            ReturnValue<'r, v8::Boolean>,
        ) -> Intercepted,
    E: Copy + for<'a, 'b, 'r> Fn(&mut PinScope<'a, 'b>, PropArgs<'a>, ReturnValue<'r, v8::Array>),
{
    template.set_named_property_handler(
        NamedPropertyHandlerConfiguration::new()
            .getter(interop::asked(getter))
            .setter(interop::given(setter))
            .deleter(interop::removed(deleter))
            .enumerator(interop::named(enumerator))
            .flags(v8::PropertyHandlerFlags::ONLY_INTERCEPT_STRINGS),
    );
}

// ---- Shared ----

/// The element the object asked about hangs off.
fn facet_element(
    scope: &PinScope<'_, '_>,
    args: &PropertyCallbackArguments<'_>,
) -> Result<stint_dom::NodeKey, Thrown> {
    let (_, key) =
        interop::tagged_of(scope, args.holder()).ok_or_else(|| interop::illegal(scope))?;
    interop::world(scope)
        .platform_objects
        .get(key)
        .and_then(Kept::element)
        .ok_or_else(|| interop::illegal(scope))
}

/// Whether the prototype chain of the holder answers `name`, which the
/// handler must then leave alone.
fn on_prototype(
    scope: &PinScope<'_, '_>,
    args: &PropertyCallbackArguments<'_>,
    name: Local<'_, v8::Name>,
) -> bool {
    args.holder()
        .get_prototype(scope)
        .and_then(|prototype| prototype.to_object(scope))
        .is_some_and(|prototype| prototype.has(scope, name.cast()).unwrap_or(false))
}

// ---- `style` ----

/// The element the object is the computed style of, when it is one.
fn computed(
    scope: &PinScope<'_, '_>,
    args: &PropertyCallbackArguments<'_>,
) -> Option<Option<stint_dom::NodeKey>> {
    let (_, key) = interop::tagged_of(scope, args.holder())?;
    match interop::world(scope).platform_objects.get(key) {
        Some(Kept::Computed(element)) => Some(*element),
        _ => None,
    }
}

fn style_named_get<'s, 'i, 'a, 'r>(
    scope: &mut PinScope<'s, 'i>,
    name: Local<'a, v8::Name>,
    args: PropertyCallbackArguments<'a>,
    mut rv: ReturnValue<'r, Value>,
) -> v8::Intercepted {
    let property = name.to_rust_string_lossy(scope);
    if on_prototype(scope, &args, name) {
        return v8::Intercepted::kNo;
    }
    if let Some(element) = computed(scope, &args) {
        let css = style::css_name(&property);
        return match crate::native::css_style_declaration::value(scope, element, &css) {
            Some(value) => {
                rv.set(interop::string(scope, &value));
                v8::Intercepted::kYes
            }
            None => v8::Intercepted::kNo,
        };
    }
    let Ok(declarations) = declarations(scope, &args) else {
        return v8::Intercepted::kNo;
    };
    // A property that is not set reads as the empty string, as CSSOM says.
    let value = style::value_of(&declarations, &style::css_name(&property)).unwrap_or_default();
    rv.set(interop::string(scope, value));
    v8::Intercepted::kYes
}

fn style_named_set<'s, 'i, 'a, 'r>(
    scope: &mut PinScope<'s, 'i>,
    name: Local<'a, v8::Name>,
    value: Local<'a, Value>,
    args: PropertyCallbackArguments<'a>,
    mut rv: ReturnValue<'r, v8::Boolean>,
) -> v8::Intercepted {
    let property = name.to_rust_string_lossy(scope);
    if on_prototype(scope, &args, name) {
        return v8::Intercepted::kNo;
    }
    if computed(scope, &args).is_some() {
        crate::dom_exception::throw(
            scope,
            "NoModificationAllowedError",
            "These styles are computed, and therefore read-only.",
        );
        return v8::Intercepted::kYes;
    }
    let mut set = || -> Result<(), Thrown> {
        let element = facet_element(scope, &args)?;
        let text = interop::to_string(scope, value)?;
        let mut declarations = declarations(scope, &args)?;
        let css = style::css_name(&property);
        declarations.retain(|declaration| declaration.name != css);
        // `!important` at the end of the value is the priority.
        if !text.is_empty() {
            let (value, important) = style::split_priority(text.trim());
            declarations.push(Declaration {
                name: css,
                value: value.to_owned(),
                important,
            });
        }
        let mut cx = Cx::new(scope);
        style::store(&mut cx, element, &declarations);
        Ok(())
    };
    let _ = set();
    rv.set_bool(true);
    v8::Intercepted::kYes
}

/// `delete style.color` drops the declaration.
fn style_named_delete<'s, 'i, 'a, 'r>(
    scope: &mut PinScope<'s, 'i>,
    name: Local<'a, v8::Name>,
    args: PropertyCallbackArguments<'a>,
    mut rv: ReturnValue<'r, v8::Boolean>,
) -> v8::Intercepted {
    let property = name.to_rust_string_lossy(scope);
    if on_prototype(scope, &args, name) {
        return v8::Intercepted::kNo;
    }
    let mut dropped = || -> Result<bool, Thrown> {
        let element = facet_element(scope, &args)?;
        let mut declarations = declarations(scope, &args)?;
        let css = style::css_name(&property);

        declarations.retain(|declaration| declaration.name != css);
        let mut cx = Cx::new(scope);
        style::store(&mut cx, element, &declarations);
        Ok(true)
    };
    match dropped() {
        Ok(dropped) => rv.set_bool(dropped),
        Err(_) => return v8::Intercepted::kNo,
    }
    v8::Intercepted::kYes
}

/// The property at `index`, as CSS spells it; the empty string past the
/// end, as the indexed getter of CSSOM says.
fn style_at<'s, 'i, 'a, 'r>(
    scope: &mut PinScope<'s, 'i>,
    index: u32,
    args: PropertyCallbackArguments<'a>,
    mut rv: ReturnValue<'r, Value>,
) -> v8::Intercepted {
    if computed(scope, &args).is_some() {
        return match stint_dom::style_names().nth(index as usize) {
            Some(name) => {
                rv.set(interop::string(scope, name));
                v8::Intercepted::kYes
            }
            None => v8::Intercepted::kNo,
        };
    }
    let Ok(declarations) = declarations(scope, &args) else {
        return v8::Intercepted::kNo;
    };
    let name = declarations
        .get(index as usize)
        .map_or_else(String::new, |declaration| declaration.name.clone());
    rv.set(interop::string(scope, &name));
    v8::Intercepted::kYes
}

/// The declarations a `style` holds, under the names scripts use for them.
fn style_enumerate<'s, 'i, 'a, 'r>(
    scope: &mut PinScope<'s, 'i>,
    args: PropertyCallbackArguments<'a>,
    mut rv: ReturnValue<'r, v8::Array>,
) {
    if computed(scope, &args).is_some() {
        let names: Vec<Local<'s, Value>> = stint_dom::style_names()
            .map(|name| interop::string(scope, &style::script_name(name)))
            .collect();
        return rv.set(v8::Array::new_with_elements(scope, &names));
    }
    let Ok(declarations) = declarations(scope, &args) else {
        return;
    };
    let names: Vec<Local<'s, Value>> = declarations
        .iter()
        .map(|declaration| interop::string(scope, &style::script_name(&declaration.name)))
        .collect();
    rv.set(v8::Array::new_with_elements(scope, &names));
}

fn declarations(
    scope: &mut PinScope<'_, '_>,
    args: &PropertyCallbackArguments<'_>,
) -> Result<Vec<Declaration>, Thrown> {
    let element = facet_element(scope, args)?;
    let mut cx = Cx::new(scope);
    Ok(style::read(&mut cx, element))
}

// ---- `dataset` ----

/// The attribute a `dataset` property names: `fooBar` is `data-foo-bar`.
fn data_attribute(property: &str) -> Option<String> {
    if property.is_empty() || property.starts_with(char::is_uppercase) || property.contains('-') {
        return None;
    }
    let mut name = String::from("data-");
    for letter in property.chars() {
        if letter.is_ascii_uppercase() {
            name.push('-');
            name.push(letter.to_ascii_lowercase());
        } else {
            name.push(letter);
        }
    }
    Some(name)
}

/// A `data-foo-bar` attribute as `dataset` knows it: `fooBar`.
fn script_data_name(local: &str) -> Option<String> {
    let rest = local.strip_prefix("data-")?;
    if rest.is_empty() || rest.starts_with('-') {
        return None;
    }
    let mut name = String::with_capacity(rest.len());
    let mut upper = false;
    for letter in rest.chars() {
        if letter == '-' {
            upper = true;
        } else if upper {
            name.push(letter.to_ascii_uppercase());
            upper = false;
        } else {
            name.push(letter);
        }
    }
    Some(name)
}

fn dataset_named_get<'s, 'i, 'a, 'r>(
    scope: &mut PinScope<'s, 'i>,
    name: Local<'a, v8::Name>,
    args: PropertyCallbackArguments<'a>,
    mut rv: ReturnValue<'r, Value>,
) -> v8::Intercepted {
    let property = name.to_rust_string_lossy(scope);
    if on_prototype(scope, &args, name) {
        return v8::Intercepted::kNo;
    }
    let Some(attribute) = data_attribute(&property) else {
        return v8::Intercepted::kNo;
    };
    let Ok(element) = facet_element(scope, &args) else {
        return v8::Intercepted::kNo;
    };
    let value = interop::world(scope)
        .with_document(|document| document.attribute(element, &attribute).map(str::to_owned));
    match value {
        Some(value) => {
            rv.set(interop::string(scope, &value));
            v8::Intercepted::kYes
        }
        None => v8::Intercepted::kNo,
    }
}

/// `dataset.x = null` removes the attribute, as writing nothing does.
fn dataset_named_set<'s, 'i, 'a, 'r>(
    scope: &mut PinScope<'s, 'i>,
    name: Local<'a, v8::Name>,
    value: Local<'a, Value>,
    args: PropertyCallbackArguments<'a>,
    mut rv: ReturnValue<'r, v8::Boolean>,
) -> v8::Intercepted {
    let property = name.to_rust_string_lossy(scope);
    let Some(attribute) = data_attribute(&property) else {
        return v8::Intercepted::kNo;
    };
    let Ok(element) = facet_element(scope, &args) else {
        return v8::Intercepted::kNo;
    };
    if value.is_null_or_undefined() {
        interop::change(scope, |document| {
            document.remove_attribute(element, &attribute);
        });
    } else if let Ok(text) = interop::to_string(scope, value) {
        interop::change(scope, |document| {
            document.set_attribute_html(element, &attribute, &text);
        });
    }
    rv.set_bool(true);
    v8::Intercepted::kYes
}

/// `delete dataset.x` removes the attribute.
fn dataset_named_delete<'s, 'i, 'a, 'r>(
    scope: &mut PinScope<'s, 'i>,
    name: Local<'a, v8::Name>,
    args: PropertyCallbackArguments<'a>,
    mut rv: ReturnValue<'r, v8::Boolean>,
) -> v8::Intercepted {
    let property = name.to_rust_string_lossy(scope);
    if on_prototype(scope, &args, name) {
        return v8::Intercepted::kNo;
    }
    let Some(attribute) = data_attribute(&property) else {
        return v8::Intercepted::kNo;
    };
    let Ok(element) = facet_element(scope, &args) else {
        return v8::Intercepted::kNo;
    };
    interop::change(scope, |document| {
        document.remove_attribute(element, &attribute);
    });
    rv.set_bool(true);
    v8::Intercepted::kYes
}

/// The `data-*` attributes of the element, under their `dataset` names.
fn dataset_enumerate<'s, 'i, 'a, 'r>(
    scope: &mut PinScope<'s, 'i>,
    args: PropertyCallbackArguments<'a>,
    mut rv: ReturnValue<'r, v8::Array>,
) {
    let Ok(element) = facet_element(scope, &args) else {
        return;
    };
    let names: Vec<Local<'s, Value>> = interop::world(scope).with_document(|document| {
        document
            .attributes(element)
            .iter()
            .filter_map(|attribute| script_data_name(&attribute.name.local))
            .map(|name| interop::string(scope, &name))
            .collect()
    });
    rv.set(v8::Array::new_with_elements(scope, &names));
}

// ---- `classList` ----

/// The tokens of the element a `classList` answers for.
fn classes_of(
    scope: &PinScope<'_, '_>,
    args: &PropertyCallbackArguments<'_>,
) -> Result<Vec<String>, Thrown> {
    let element = facet_element(scope, args)?;
    Ok(interop::world(scope)
        .with_document(|document| crate::native::dom_token_list::unique(document.classes(element))))
}

fn class_list_at<'s, 'i, 'a, 'r>(
    scope: &mut PinScope<'s, 'i>,
    index: u32,
    args: PropertyCallbackArguments<'a>,
    mut rv: ReturnValue<'r, Value>,
) -> v8::Intercepted {
    let Ok(classes) = classes_of(scope, &args) else {
        return v8::Intercepted::kNo;
    };
    match classes.get(index as usize) {
        Some(class) => {
            rv.set(interop::string(scope, class));
            v8::Intercepted::kYes
        }
        None => v8::Intercepted::kNo,
    }
}

/// The positions of a `classList`'s tokens, so scripts can enumerate them.
fn class_list_enumerate<'s, 'i, 'a, 'r>(
    scope: &mut PinScope<'s, 'i>,
    args: PropertyCallbackArguments<'a>,
    mut rv: ReturnValue<'r, v8::Array>,
) {
    let Ok(classes) = classes_of(scope, &args) else {
        return;
    };
    let indexes: Vec<Local<'s, Value>> = (0..classes.len())
        .map(|index| v8::Integer::new_from_unsigned(scope, index as u32).cast())
        .collect();
    rv.set(v8::Array::new_with_elements(scope, &indexes));
}
