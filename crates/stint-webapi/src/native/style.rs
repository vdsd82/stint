//! What an element's `style` reads and writes: the declarations of its
//! `style` attribute, kept the way browsers keep them.

use stint_dom::NodeKey;

use crate::glue::Cx;

/// One declaration of a `style` attribute.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Declaration {
    /// The property, in lower case and with dashes, as CSS writes it.
    pub name: String,
    pub value: String,
    pub important: bool,
}

/// The declarations of a `style` attribute's text.
pub(crate) fn parse(text: &str) -> Vec<Declaration> {
    use cssparser::{Delimiter, Parser};
    let mut parser = Parser::new(text);
    let mut declarations: Vec<Declaration> = Vec::new();
    let mut positions = std::collections::HashMap::<String, usize>::new();
    while !parser.is_exhausted() {
        // Only a top-level semicolon ends a declaration. Let the CSS
        // tokenizer skip strings, comments, escaped delimiters and blocks.
        let parsed = parser.parse_until_after::<_, _, ()>(Delimiter::Semicolon, |part| {
            let name = property_name(part.expect_ident()?);
            part.expect_colon()?;
            let start = part.position();
            while part.next_including_whitespace_and_comments().is_ok() {}
            let raw = part.slice_from(start).trim();
            let (value, important) = split_priority(raw);
            Ok(Declaration {
                name,
                value: value.to_owned(),
                important,
            })
        });
        if let Ok(declaration) = parsed {
            if let Some(&index) = positions.get(&declaration.name) {
                if !declarations[index].important || declaration.important {
                    declarations[index] = declaration;
                }
            } else {
                positions.insert(declaration.name.clone(), declarations.len());
                declarations.push(declaration);
            }
        }
    }
    declarations
}

pub(crate) fn property_name(name: &str) -> String {
    if name.starts_with("--") {
        name.to_owned()
    } else {
        name.to_ascii_lowercase()
    }
}

pub(crate) fn split_priority(raw: &str) -> (&str, bool) {
    if let Some((value, priority)) = raw.rsplit_once('!')
        && priority.trim().eq_ignore_ascii_case("important")
    {
        (value.trim_end(), true)
    } else {
        (raw, false)
    }
}

/// The declarations as a `style` attribute and `cssText` write them: each
/// ending in a semicolon, separated by a space.
pub(crate) fn write(declarations: &[Declaration]) -> String {
    let mut out = String::new();
    for declaration in declarations {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&declaration.name);
        out.push_str(": ");
        out.push_str(&declaration.value);
        if declaration.important {
            out.push_str(" !important");
        }
        out.push(';');
    }
    out
}

/// The element's declarations.
pub(crate) fn read(cx: &mut Cx<'_, '_, '_>, element: NodeKey) -> Vec<Declaration> {
    cx.read(|_, document| parse(document.attribute(element, "style").unwrap_or_default()))
}

/// Make the element's `style` attribute say these, and nothing else.
pub(crate) fn store(cx: &mut Cx<'_, '_, '_>, element: NodeKey, declarations: &[Declaration]) {
    let text = write(declarations);
    cx.change(|document| document.set_attribute_html(element, "style", &text));
}

/// A declaration's value, without its priority.
pub(crate) fn value_of<'a>(declarations: &'a [Declaration], css: &str) -> Option<&'a str> {
    declarations
        .iter()
        .find(|declaration| declaration.name == css)
        .map(|declaration| declaration.value.as_str())
}

/// A property as JavaScript spells it, as CSS does: `backgroundColor` is
/// `background-color`, and `WebkitTransform` is `-webkit-transform`.
pub(crate) fn css_name(property: &str) -> String {
    if property.contains('-') {
        return property_name(property);
    }
    // `float` was a reserved word, so scripts have another name for it.
    if property == "cssFloat" {
        return "float".to_owned();
    }
    // Only `ms` is a prefix browsers write in lower case.
    if let Some(rest) = property.strip_prefix("ms")
        && rest.starts_with(char::is_uppercase)
    {
        return format!("-ms-{}", rest.to_ascii_lowercase());
    }
    let mut name = String::with_capacity(property.len() + 2);
    for letter in property.chars() {
        if letter.is_ascii_uppercase() {
            name.push('-');
            name.push(letter.to_ascii_lowercase());
        } else {
            name.push(letter);
        }
    }
    name
}

/// A CSS property as a script writes it: `margin-top` as `marginTop` and
/// `-webkit-x` as `webkitX`. Custom properties keep their dashes.
pub(crate) fn script_name(css: &str) -> String {
    if css.starts_with("--") {
        return css.to_owned();
    }
    let mut name = String::with_capacity(css.len());
    let mut upper = false;
    for letter in css.trim_start_matches('-').chars() {
        if letter == '-' {
            upper = true;
        } else if upper {
            name.push(letter.to_ascii_uppercase());
            upper = false;
        } else {
            name.push(letter);
        }
    }
    name
}
