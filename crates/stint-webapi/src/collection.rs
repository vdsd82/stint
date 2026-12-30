//! Live collections: the `HTMLCollection`s and `NodeList`s that list what
//! the document holds now, every time they are asked, and the other
//! platform objects that answer to an index.
//!
//! A live collection is an object with a `length` and items by index, both
//! answered from the document each time. What it lists is a
//! [`Collection`] the world keeps, with the last answer and the document
//! version it was good for. The object itself is a platform object, made
//! once for what it lists: `node.childNodes` is the same object each time.
//! An element's `attributes` and a list of rectangles answer to an index
//! the same way.

use stint_dom::NodeKey;
use v8::{Intercepted, Local, Object, ObjectTemplate, PinScope, ReturnValue, Value};

use crate::glue::Cx;
use crate::interop;
use crate::native::attr;
use crate::platform::Object as Platform;
use crate::world::{Collection, Interface};

/// Give an instance template what answers `length` and the items by
/// index: a live collection's, or an element's `attributes`.
pub fn decorate(template: Local<'_, ObjectTemplate>) {
    template.set_named_property_handler(
        v8::NamedPropertyHandlerConfiguration::new()
            .getter(interop::asked(length))
            .flags(v8::PropertyHandlerFlags::ONLY_INTERCEPT_STRINGS),
    );
    template.set_indexed_property_handler(
        v8::IndexedPropertyHandlerConfiguration::new()
            .getter(interop::item(at))
            .enumerator(interop::named(indices)),
    );
}

/// What an object answering to an index holds.
enum Listing {
    Nodes(Collection),
    Attributes(NodeKey),
    Rects(Vec<NodeKey>),
}

impl Listing {
    /// The object's items, as platform objects or nodes.
    fn count(&self, scope: &PinScope<'_, '_>) -> usize {
        match self {
            Self::Nodes(what) => interop::world(scope).collection_len(what),
            Self::Attributes(element) => {
                interop::world(scope).with_document(|document| document.attributes(*element).len())
            }
            Self::Rects(rects) => rects.len(),
        }
    }

    /// The item at `index`, as a wrapper of whatever kind it is.
    fn at<'s>(&self, scope: &mut PinScope<'s, '_>, index: u32) -> Option<Local<'s, Object>> {
        let index = index as usize;
        match self {
            Self::Nodes(what) => {
                let key = interop::world(scope).collection_at(what, index)?;
                interop::wrap_node(scope, key)
            }
            Self::Attributes(element) => {
                let mut cx = Cx::new(scope);
                let object = attr::object_at(&mut cx, *element, index)?;
                interop::wrap_platform(cx.scope_mut(), object.key, Interface::Attr)
            }
            Self::Rects(rects) => {
                let key = *rects.get(index)?;
                interop::wrap_platform(scope, key, Interface::DomRect)
            }
        }
    }
}

/// A `NodeList` of the nodes there are now, which does not change
/// after: what a method answers when it is not generated from the IDL.
pub fn node_list<'s>(
    scope: &mut PinScope<'s, '_>,
    nodes: Vec<stint_dom::NodeKey>,
) -> Option<Local<'s, Object>> {
    let object = Platform::NodeList(Collection::Fixed(nodes.into()));
    let interface = object.interface();
    let key = interop::world_mut(scope).platform_objects.insert(object);
    interop::wrap_platform(scope, key, interface)
}

/// An `HTMLCollection` of the elements there are now.
pub fn elements<'s>(
    scope: &mut PinScope<'s, '_>,
    nodes: Vec<NodeKey>,
) -> Option<Local<'s, Object>> {
    let object = Platform::HtmlCollection(Collection::Fixed(nodes.into()));
    let interface = object.interface();
    let key = interop::world_mut(scope).platform_objects.insert(object);
    interop::wrap_platform(scope, key, interface)
}

/// What the object a property was asked of holds.
fn listing(scope: &PinScope<'_, '_>, args: &v8::PropertyCallbackArguments<'_>) -> Option<Listing> {
    let (_, key) = interop::tagged_of(scope, args.holder())?;
    match interop::world(scope).platform_objects.get(key)? {
        Platform::NodeList(what) | Platform::HtmlCollection(what) => {
            Some(Listing::Nodes(what.clone()))
        }
        Platform::Attributes(element) => Some(Listing::Attributes(*element)),
        Platform::Rects(rects) => Some(Listing::Rects(rects.clone())),
        _ => None,
    }
}

fn length<'s, 'i, 'a, 'r>(
    scope: &mut PinScope<'s, 'i>,
    name: Local<'a, v8::Name>,
    args: v8::PropertyCallbackArguments<'a>,
    mut rv: ReturnValue<'r, Value>,
) -> Intercepted {
    let asked = name.to_rust_string_lossy(scope);
    if asked != "length" {
        return by_name(scope, &asked, name, &args, rv);
    }
    let Some(what) = listing(scope, &args) else {
        return Intercepted::kNo;
    };
    let count = what.count(scope);
    rv.set(interop::number(scope, count as f64));
    Intercepted::kYes
}

/// `document.forms.login`: the element of an `HTMLCollection` with that
/// `id` or `name`, unless the collection has a member called so.
fn by_name<'s>(
    scope: &mut PinScope<'s, '_>,
    asked: &str,
    name: Local<'_, v8::Name>,
    args: &v8::PropertyCallbackArguments<'_>,
    mut rv: ReturnValue<'_, Value>,
) -> Intercepted {
    let elements = {
        let world = interop::world(scope);
        let Some((_, key)) = interop::tagged_of(scope, args.holder()) else {
            return Intercepted::kNo;
        };
        match world.platform_objects.get(key) {
            Some(Platform::HtmlCollection(what)) => Some(what.clone()),
            Some(Platform::Attributes(_)) => None,
            _ => return Intercepted::kNo,
        }
    };
    let Some(elements) = elements else {
        return attribute(scope, name, args, rv);
    };
    if asked.is_empty() || is_member(scope, name, args) {
        return Intercepted::kNo;
    }
    let found = {
        let world = interop::world(scope);
        (0..world.collection_len(&elements))
            .filter_map(|index| world.collection_at(&elements, index))
            .find(|key| {
                world.with_document(|document| {
                    ["id", "name"]
                        .iter()
                        .any(|attribute| document.attribute(*key, attribute) == Some(asked))
                })
            })
    };
    match found.and_then(|key| interop::wrap_node(scope, key)) {
        Some(element) => {
            rv.set(element.cast());
            Intercepted::kYes
        }
        None => Intercepted::kNo,
    }
}

/// Whether the object has a member called so, which comes first.
fn is_member(
    scope: &PinScope<'_, '_>,
    name: Local<'_, v8::Name>,
    args: &v8::PropertyCallbackArguments<'_>,
) -> bool {
    args.holder()
        .get_prototype(scope)
        .and_then(|prototype| prototype.to_object(scope))
        .is_some_and(|prototype| prototype.has(scope, name.cast()).unwrap_or(false))
}

/// `element.attributes.href`: what `getNamedItem` finds.
fn attribute<'s>(
    scope: &mut PinScope<'s, '_>,
    name: Local<'_, v8::Name>,
    args: &v8::PropertyCallbackArguments<'_>,
    mut rv: ReturnValue<'_, Value>,
) -> Intercepted {
    if is_member(scope, name, args) {
        return Intercepted::kNo;
    }
    let map = args.holder();
    let find = map
        .get(scope, interop::name(scope, "getNamedItem").cast())
        .filter(|find| find.is_function());
    let found = find.and_then(|find| {
        find.cast::<v8::Function>()
            .call(scope, map.cast(), &[name.cast()])
    });
    match found {
        Some(found) if found.is_object() => {
            rv.set(found);
            Intercepted::kYes
        }
        _ => Intercepted::kNo,
    }
}

fn at<'s, 'i, 'a, 'r>(
    scope: &mut PinScope<'s, 'i>,
    index: u32,
    args: v8::PropertyCallbackArguments<'a>,
    mut rv: ReturnValue<'r, Value>,
) -> Intercepted {
    let Some(what) = listing(scope, &args) else {
        return Intercepted::kNo;
    };
    let Some(wrapper) = what.at(scope, index) else {
        return Intercepted::kNo;
    };
    rv.set(wrapper.cast());
    Intercepted::kYes
}

fn indices<'s, 'i, 'a, 'r>(
    scope: &mut PinScope<'s, 'i>,
    args: v8::PropertyCallbackArguments<'a>,
    mut rv: ReturnValue<'r, v8::Array>,
) {
    let Some(what) = listing(scope, &args) else {
        return;
    };
    let count = what.count(scope);
    let indices: Vec<Local<'s, Value>> = (0..count)
        .map(|index| v8::Integer::new_from_unsigned(scope, index as u32).cast())
        .collect();
    rv.set(v8::Array::new_with_elements(scope, &indices));
}

#[cfg(test)]
mod tests {
    use stint_dom::{Document, parse_html};

    use super::*;

    fn keys(document: &Document, what: Collection) -> Vec<String> {
        what.items(document)
            .into_iter()
            .map(|key| document.text_content(key))
            .collect()
    }

    #[test]
    fn collections_list_what_the_document_holds_now() {
        let mut document = parse_html(
            b"<html><body><p class='a'>one</p><div><p class='a b'>two</p><span name='n'>s</span></div>\
             <a name='x'>anchor</a><a href='/h'>link</a></body></html>".as_slice(),
        )
        .document;
        let root = document.document_node();
        let div = document
            .elements_by_tag_name(root, "div")
            .into_iter()
            .next()
            .expect("div");
        assert_eq!(
            keys(
                &document,
                Collection::Tag {
                    root,
                    tag: "p".to_owned()
                }
            ),
            ["one", "two"]
        );
        assert_eq!(
            keys(
                &document,
                Collection::Class {
                    root,
                    class: "b".to_owned()
                }
            ),
            ["two"]
        );
        assert_eq!(
            keys(
                &document,
                Collection::Tag {
                    root: div,
                    tag: "*".to_owned()
                }
            ),
            ["two", "s"]
        );
        assert_eq!(keys(&document, Collection::Children(div)), ["two", "s"]);
        assert_eq!(keys(&document, Collection::Name("n".to_owned())), ["s"]);
        assert_eq!(keys(&document, Collection::Anchors), ["anchor"]);
        assert_eq!(keys(&document, Collection::Links), ["link"]);
        let two = document.elements_by_tag_name(div, "p")[0];
        document.remove(two);
        assert_eq!(keys(&document, Collection::Children(div)), ["s"]);
        assert_eq!(
            keys(
                &document,
                Collection::Class {
                    root,
                    class: "a".to_owned()
                }
            ),
            ["one"]
        );
    }
}
