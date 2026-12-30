//! What `getComputedStyle` answers, from the stylesheets of the document or
//! the shadow tree an element is in. The working out is `stint-dom`'s; here
//! is when it has to be done again.

use rustc_hash::FxHashMap as HashMap;
use std::rc::Rc;

use stint_dom::{Computed, NodeKey, ReadStyles, Setting, Sources};
use v8::PinScope;

use crate::interop;

/// The styles worked out so far, and what they were worked out from.
#[derive(Default)]
pub(crate) struct Styles {
    /// The document's version, that of its stylesheets, and how often
    /// scripts have changed the rules.
    version: u64,
    sheets: u64,
    rules: f64,
    owned: HashMap<NodeKey, String>,
    adopted: Vec<String>,
    /// By the document, or the root of a shadow tree.
    trees: HashMap<NodeKey, Rc<Computed>>,
    read: ReadStyles,
}

/// Ask about the style of an element. `None` when it is in no document, and
/// has none.
pub(crate) fn ask<R>(
    scope: &mut PinScope<'_, '_>,
    element: NodeKey,
    answer: impl FnOnce(&Computed, &Setting<'_>) -> R,
) -> Option<R> {
    refresh(scope);
    let computed = {
        let mut world = interop::world_mut(scope);
        let mut styles = std::mem::take(&mut world.styles);
        let computed = tree(&world, &mut styles, element, 0);
        world.styles = styles;
        computed?
    };
    let world = interop::world(scope);
    let address = |url: &str| world.resolve(url).unwrap_or_else(|| url.to_owned());
    Some(world.with_document(|document| {
        answer(
            &computed,
            &Setting {
                document,
                address: &address,
            },
        )
    }))
}

/// What the document says under a name the bundled scripts gave it.
fn told<'s>(scope: &mut PinScope<'s, '_>, name: &str) -> Option<v8::Local<'s, v8::Value>> {
    let key = interop::world(scope).document_node();
    let document = interop::wrap_node(scope, key)?;
    document.get(scope, interop::name(scope, name).cast())
}

/// Forget the styles, if a stylesheet has changed since.
fn refresh(scope: &mut PinScope<'_, '_>) {
    let rules = told(scope, "__stintCSSVersion")
        .and_then(|version| version.number_value(scope))
        .unwrap_or(0.0);
    {
        let mut world = interop::world_mut(scope);
        let version = world.with_document(stint_dom::Document::version);
        let changed = rules != world.styles.rules;
        if !changed && version == world.styles.version && !world.styles.trees.is_empty() {
            return;
        }
        let sheets = world.with_document_mut(stint_dom::Document::styles_version);
        let styles = &mut world.styles;
        styles.version = version;
        if !changed && sheets == styles.sheets && !styles.trees.is_empty() {
            return;
        }
        styles.sheets = sheets;
        styles.rules = rules;
        styles.trees.clear();
        styles.owned.clear();
        styles.adopted.clear();
    }
    // Scripts have changed no rule: what the elements say is all there is.
    if rules == 0.0 {
        return;
    }
    let Some(told) = told(scope, "__stintScriptedStyles") else {
        return;
    };
    let told = told.to_rust_string_lossy(scope);
    let Ok((owned, adopted)) = serde_json::from_str::<(Vec<(usize, String)>, _)>(&told) else {
        return;
    };
    let mut world = interop::world_mut(scope);
    let owned = world.with_document(|document| {
        let elements = document.elements_by_tag_name(document.document_node(), "style");
        owned
            .into_iter()
            .filter_map(|(at, css)| Some((*elements.get(at)?, css)))
            .collect()
    });
    world.styles.owned = owned;
    world.styles.adopted = adopted;
}

/// The styles for the tree an element is in.
fn tree(
    world: &crate::World,
    styles: &mut Styles,
    element: NodeKey,
    depth: usize,
) -> Option<Rc<Computed>> {
    let root = world.with_document(|document| document.ancestors(element).last())?;
    if let Some(known) = styles.trees.get(&root) {
        return Some(known.clone());
    }
    let outer = if root == world.document_node() {
        None
    } else {
        let host = world.shadow_host(root).filter(|_| depth < 64)?;
        Some((host, tree(world, styles, host, depth + 1)?))
    };
    let sources = Sources {
        external: &|_, _| None,
        owned: &styles.owned,
        adopted: if outer.is_none() {
            &styles.adopted
        } else {
            &[]
        },
    };
    let computed = world.with_document(|document| {
        Rc::new(Computed::of(
            document,
            root,
            world.viewport,
            &sources,
            &mut styles.read,
            outer,
        ))
    });
    styles.trees.insert(root, computed.clone());
    Some(computed)
}
