//! `DOMTokenList`: an element's `class` attribute as tokens. A token is
//! a word without whitespace in it; the order is the attribute's.

use stint_dom::NodeKey;

use crate::glue::{Cx, Thrown};
use crate::platform::Object as Kept;
use crate::world::Interface;

pub fn get_length(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<u32, Thrown> {
    let element = element(cx, this)?;
    let count = tokens(cx, element).len();
    Ok(u32::try_from(count).unwrap_or(u32::MAX))
}

/// The token at `index`.
pub fn item(cx: &mut Cx<'_, '_, '_>, this: NodeKey, index: u32) -> Result<Option<String>, Thrown> {
    let element = element(cx, this)?;
    Ok(tokens(cx, element).into_iter().nth(index as usize))
}

pub fn get_value(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    let element = element(cx, this)?;
    Ok(tokens(cx, element).join(" "))
}

/// The attribute as the value says it, split on whitespace.
pub fn set_value(cx: &mut Cx<'_, '_, '_>, this: NodeKey, value: String) -> Result<(), Thrown> {
    let element = element(cx, this)?;
    let tokens = unique(value.split_ascii_whitespace());
    store(cx, element, &tokens);
    Ok(())
}

pub fn contains(cx: &mut Cx<'_, '_, '_>, this: NodeKey, token: String) -> Result<bool, Thrown> {
    let element = element(cx, this)?;
    Ok(tokens(cx, element).contains(&token))
}

/// Add each token that is not there yet.
pub fn add(cx: &mut Cx<'_, '_, '_>, this: NodeKey, added: Vec<String>) -> Result<(), Thrown> {
    let element = element(cx, this)?;
    let added = checked_all(cx, added)?;
    let mut tokens = tokens(cx, element);
    for token in added {
        if !tokens.contains(&token) {
            tokens.push(token);
        }
    }
    store(cx, element, &tokens);
    Ok(())
}

/// Take each token out.
pub fn remove(cx: &mut Cx<'_, '_, '_>, this: NodeKey, removed: Vec<String>) -> Result<(), Thrown> {
    let element = element(cx, this)?;
    let removed = checked_all(cx, removed)?;
    let tokens: Vec<String> = tokens(cx, element)
        .into_iter()
        .filter(|token| !removed.contains(token))
        .collect();
    store(cx, element, &tokens);
    Ok(())
}

/// Turn the token over, or to `force` when given: true when it is there
/// afterwards.
pub fn toggle(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    token: String,
    force: Option<bool>,
) -> Result<bool, Thrown> {
    let element = element(cx, this)?;
    let token = checked(cx, token)?;
    let mut tokens = tokens(cx, element);
    let present = tokens.contains(&token);
    let after = force.unwrap_or(!present);
    if after && !present {
        tokens.push(token);
    } else if !after && present {
        tokens.retain(|other| *other != token);
    }
    store(cx, element, &tokens);
    Ok(after)
}

/// Swap `token` for `new_token`, when `token` is there.
pub fn replace(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    token: String,
    new_token: String,
) -> Result<bool, Thrown> {
    let element = element(cx, this)?;
    let token = checked(cx, token)?;
    let new_token = checked(cx, new_token)?;
    let mut tokens = tokens(cx, element);
    let Some(at) = tokens.iter().position(|other| *other == token) else {
        return Ok(false);
    };
    if let Some(other) = tokens.iter().position(|t| *t == new_token) {
        if other != at {
            tokens[at.min(other)] = new_token;
            tokens.remove(at.max(other));
        }
    } else {
        tokens[at] = new_token;
    }
    store(cx, element, &tokens);
    Ok(true)
}

/// The element whose `classList` the object is.
fn element(cx: &Cx<'_, '_, '_>, this: NodeKey) -> Result<NodeKey, Thrown> {
    cx.world()
        .platform_objects
        .get(this)
        .filter(|object| object.interface() == Interface::DomTokenList)
        .and_then(Kept::element)
        .ok_or_else(|| cx.throw("Illegal invocation"))
}

fn tokens(cx: &mut Cx<'_, '_, '_>, element: NodeKey) -> Vec<String> {
    cx.read(|_, document| crate::native::dom_token_list::unique(document.classes(element)))
}

fn store(cx: &mut Cx<'_, '_, '_>, element: NodeKey, tokens: &[String]) {
    let text = tokens.join(" ");
    cx.change(|document| document.set_attribute_html(element, "class", &text));
}

/// The tokens a method was given, each checked.
fn checked_all(cx: &mut Cx<'_, '_, '_>, tokens: Vec<String>) -> Result<Vec<String>, Thrown> {
    tokens.into_iter().map(|token| checked(cx, token)).collect()
}

/// A token as it must be: not empty, and no whitespace in it.
fn checked(cx: &mut Cx<'_, '_, '_>, token: String) -> Result<String, Thrown> {
    if token.is_empty() {
        return Err(cx.error("SyntaxError", "The token provided must not be empty."));
    }
    if token.bytes().any(|b| b.is_ascii_whitespace()) {
        return Err(cx.error(
            "InvalidCharacterError",
            "The token provided must not contain any space characters.",
        ));
    }
    Ok(token)
}

pub(crate) fn unique<'a>(classes: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    classes
        .filter(|class| seen.insert(*class))
        .map(str::to_owned)
        .collect()
}
