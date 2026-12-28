//! `CSSStyleDeclaration`: the `style` of an element, whose declarations
//! are the element's `style` attribute. The properties a script reads and
//! writes by name are the property handler's, in `facets.rs`.

use stint_dom::NodeKey;

use crate::glue::{Cx, Thrown};
use crate::native::style;
use crate::platform::Object as Kept;
use crate::world::Interface;

pub fn get_css_text(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    let element = element(cx, this)?;
    Ok(style::write(&style::read(cx, element)))
}

pub fn set_css_text(cx: &mut Cx<'_, '_, '_>, this: NodeKey, value: String) -> Result<(), Thrown> {
    let element = element(cx, this)?;
    cx.change(|document| document.set_attribute_html(element, "style", &value));
    Ok(())
}

pub fn get_length(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<u32, Thrown> {
    let element = element(cx, this)?;
    let count = style::read(cx, element).len();
    Ok(u32::try_from(count).unwrap_or(u32::MAX))
}

/// The property at `index`, as CSS spells it, or the empty string.
pub fn item(cx: &mut Cx<'_, '_, '_>, this: NodeKey, index: u32) -> Result<String, Thrown> {
    let element = element(cx, this)?;
    let declarations = style::read(cx, element);
    Ok(declarations
        .get(index as usize)
        .map_or_else(String::new, |declaration| declaration.name.clone()))
}

pub fn get_property_value(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    property: String,
) -> Result<String, Thrown> {
    let element = element(cx, this)?;
    let property = style::property_name(&property);
    let declarations = style::read(cx, element);
    Ok(style::value_of(&declarations, &property)
        .unwrap_or_default()
        .to_owned())
}

pub fn get_property_priority(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    property: String,
) -> Result<String, Thrown> {
    let element = element(cx, this)?;
    let property = style::property_name(&property);
    let important = style::read(cx, element)
        .iter()
        .any(|declaration| declaration.name == property && declaration.important);
    Ok(if important {
        "important".to_owned()
    } else {
        String::new()
    })
}

/// Set the property to `value` with `priority`, or remove it when the
/// value is empty.
pub fn set_property(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    property: String,
    value: String,
    priority: String,
) -> Result<(), Thrown> {
    let element = element(cx, this)?;
    let property = style::property_name(property.trim());
    let priority = priority.trim().to_ascii_lowercase();
    if matches!(property.as_str(), "" | "null" | "undefined")
        || (!value.is_empty() && !matches!(priority.as_str(), "" | "important"))
    {
        return Ok(());
    }
    let mut declarations = style::read(cx, element);
    declarations.retain(|declaration| declaration.name != property);
    if !value.is_empty() {
        declarations.push(style::Declaration {
            name: property,
            value,
            important: priority == "important",
        });
    }
    style::store(cx, element, &declarations);
    Ok(())
}

/// Remove the property, and answer what it said.
pub fn remove_property(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    property: String,
) -> Result<String, Thrown> {
    let element = element(cx, this)?;
    let property = style::property_name(property.trim());
    let mut declarations = style::read(cx, element);
    let removed = declarations
        .iter()
        .position(|declaration| declaration.name == property)
        .map(|at| declarations.remove(at).value)
        .unwrap_or_default();
    style::store(cx, element, &declarations);
    Ok(removed)
}

/// The element whose `style` the object is.
fn element(cx: &Cx<'_, '_, '_>, this: NodeKey) -> Result<NodeKey, Thrown> {
    cx.world()
        .platform_objects
        .get(this)
        .filter(|object| object.interface() == Interface::CssStyleDeclaration)
        .and_then(Kept::element)
        .ok_or_else(|| cx.throw("Illegal invocation"))
}
