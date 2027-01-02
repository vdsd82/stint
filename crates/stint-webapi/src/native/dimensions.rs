//! Explicit sizes for offsetWidth and offsetHeight. We can resolve simple
//! boxes without measuring text, running flex/grid or building a render tree.
//!
//! Of the rest this says 0, for what is in a box as for the box. A page may
//! add to one until it is as large as another, which would not end if only
//! one of the two had a size. The page as a whole is as wide as its window.
use std::rc::Rc;

use super::style::{self, Declaration};
use crate::glue::Cx;
use stint_dom::{Document, NodeKey, SelectorList};

/// The rules of a document's `style` elements.
pub type Rules = Rc<Vec<(SelectorList, Vec<Declaration>)>>;

fn length(raw: &str, basis: f64) -> Option<f64> {
    let value = if let Some(n) = raw.strip_suffix('%') {
        n.parse::<f64>().ok()? * basis / 100.
    } else if raw == "0" {
        0.
    } else {
        raw.strip_suffix("px")?.parse::<f64>().ok()?
    };
    value.is_finite().then_some(value.max(0.))
}

#[derive(Default)]
struct BoxStyle {
    width: Option<f64>,
    height: Option<f64>,
    padding: [f64; 4],
    border_box: bool,
    hidden: bool,
}
impl BoxStyle {
    fn apply(&mut self, d: &Declaration, width: f64, height: f64) {
        let raw = d.value.as_str();
        match d.name.as_str() {
            "display" => self.hidden = raw == "none",
            "box-sizing" => self.border_box = raw == "border-box",
            "width" => self.width = length(raw, width),
            "height" => self.height = length(raw, height),
            "padding" => {
                let sides: Option<Vec<_>> = raw
                    .split_ascii_whitespace()
                    .map(|n| length(n, width))
                    .collect();
                self.padding = match sides.as_deref() {
                    Some([v]) => [*v; 4],
                    Some([v, h]) => [*v, *h, *v, *h],
                    Some([t, h, b]) => [*t, *h, *b, *h],
                    Some([t, r, b, l]) => [*t, *r, *b, *l],
                    _ => return,
                };
            }
            name => {
                if let Some(i) = [
                    "padding-top",
                    "padding-right",
                    "padding-bottom",
                    "padding-left",
                ]
                .iter()
                .position(|&s| s == name)
                    && let Some(value) = length(raw, width)
                {
                    self.padding[i] = value;
                }
            }
        }
    }
    fn size(&self, axis: usize) -> f64 {
        let padding = self.padding[axis] + self.padding[axis + 2];
        let declared = if axis == 0 { self.height } else { self.width };
        let size = declared.unwrap_or_default();
        if self.border_box {
            size.max(padding)
        } else {
            size + padding
        }
    }
}

/// The size of the document's root element or its body, which are as wide as
/// the window. `None` of any other element.
pub fn whole(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Option<(i32, i32)> {
    let whole = cx.read(|_, doc| {
        let root = doc.document_element();
        Some(this) == root || doc.parent(this) == root && doc.is_html_element(this, "body")
    });
    whole.then(|| offsets(cx, this))
}

fn rules(cx: &Cx<'_, '_, '_>) -> Rules {
    let mut world = cx.world_mut();
    let version = world.with_document_mut(Document::styles_version);
    if let Some((known, rules)) = &world.boxes
        && *known == version
    {
        return rules.clone();
    }
    let rules = world.with_document(|doc| {
        let mut rules = Vec::new();
        for sheet in doc.elements_by_tag_name(doc.document_node(), "style") {
            let source = doc.text_content(sheet);
            for rule in source.split('}') {
                let Some((selector, body)) = rule.split_once('{') else {
                    continue;
                };
                if let Ok(selector) = SelectorList::parse(selector.trim()) {
                    rules.push((selector, style::parse(body)));
                }
            }
        }
        Rc::new(rules)
    });
    world.boxes = Some((version, rules.clone()));
    rules
}

pub fn offsets(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> (i32, i32) {
    let viewport = cx.world().viewport;
    if cx.read(|_, doc| doc.document_element()) == Some(this) {
        return (viewport.0 as i32, viewport.1 as i32);
    }
    if !cx.read(|_, doc| doc.is_connected(this)) {
        return (0, 0);
    }
    let rules = rules(cx);
    cx.read(|_, doc| {
        let mut lineage: Vec<_> = doc.ancestors(this).filter(|&k| doc.is_element(k)).collect();
        lineage.reverse();
        lineage.push(this);
        let mut width = f64::from(viewport.0);
        let mut height = f64::from(viewport.1);
        for key in lineage {
            let mut bounds = BoxStyle::default();
            let inline = style::parse(doc.attribute(key, "style").unwrap_or_default());
            let mut properties = Vec::new();
            for (selector, declarations) in rules.iter() {
                if selector.matches_element(doc, key) {
                    properties.extend(
                        declarations
                            .iter()
                            .map(|d| (d.important, selector.specificity(), d)),
                    );
                }
            }
            properties.extend(inline.iter().map(|d| (d.important, u32::MAX, d)));
            properties.sort_by_key(|&(important, priority, _)| (important, priority));
            for (_, _, d) in properties {
                bounds.apply(d, width, height);
            }
            if bounds.hidden {
                return (0, 0);
            }
            if key == this {
                let fills = bounds.width.is_none() && doc.is_html_element(key, "body");
                let wide = if fills { width } else { bounds.size(1) };
                return (wide.round() as i32, bounds.size(0).round() as i32);
            }
            let horizontal = bounds.padding[1] + bounds.padding[3];
            width = (bounds.width.map_or(width, |_| bounds.size(1)) - horizontal).max(0.);
            height = (bounds.size(0) - bounds.padding[0] - bounds.padding[2]).max(0.);
        }
        (0, 0)
    })
}
