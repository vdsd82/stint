//! What `getComputedStyle` answers: the values an element's properties come
//! to, from the document's stylesheets, its inline style and what a browser
//! gives every element, with inheritance and custom properties.
//!
//! Nothing is laid out, so a size that depends on it, as `width: auto` or a
//! percentage, stays as it was written. Relative units are pixels, colors
//! are `rgb()`, and a shorthand is what its longhands say.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use crate::style::{Around, Index, Sources, split};
use crate::{Document, NodeKey};

/// How deep sums of sizes may go, one in another.
const MAX_SUMS: usize = 32;
/// How deep `var()` may go before a value is taken to refer to itself, and
/// how long one may grow by it.
const MAX_VARIABLES: usize = 32;
const MAX_VALUE: usize = 1 << 16;
/// How many stylesheets are remembered.
const MAX_READ: usize = 512;

/// A declaration of any property, as a rule has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Declared {
    pub name: Arc<str>,
    pub value: Arc<str>,
    pub important: bool,
    /// Whether it uses a custom property, and so is only known for an
    /// element. One that does not is a longhand.
    open: bool,
}

/// Read a declaration, when that is what `text` is, as the longhands it
/// sets.
pub(crate) fn declare(text: &str, into: &mut Vec<Declared>) {
    let Some((name, value)) = text.split_once(':') else {
        return;
    };
    let name = name.trim();
    if name.is_empty()
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_') || byte > 127)
    {
        return;
    }
    let value = value.trim();
    let (value, important) = match value.rsplit_once('!') {
        Some((value, flag)) if flag.trim().eq_ignore_ascii_case("important") => {
            (value.trim_end(), true)
        }
        _ => (value, false),
    };
    let custom = name.starts_with("--");
    let open = has_variable(value);
    if custom || open {
        into.push(Declared {
            name: if custom {
                name.into()
            } else {
                name.to_ascii_lowercase().into()
            },
            value: value.into(),
            important,
            open,
        });
    } else if !value.is_empty() {
        expand(&name.to_ascii_lowercase(), value, &mut |name, value| {
            if acceptable(name, &value) {
                into.push(Declared {
                    name: name.into(),
                    value: value.into(),
                    important,
                    open,
                });
            }
        });
    }
}

type Map<K, V> = rustc_hash::FxHashMap<K, V>;
/// An element and one of its properties.
type Asked = (NodeKey, &'static str);
/// The element that says a value, and the value.
type Found = (NodeKey, Arc<str>);
type Ruled = Vec<Declared>;
type Values = Rc<Map<Arc<str>, Arc<str>>>;

/// What the rules and the inline style say of one element.
#[derive(Default)]
struct Matched {
    customs: Map<Arc<str>, Arc<str>>,
    /// The rest, the winning ones last.
    others: Vec<Declared>,
}

/// The styles of one document or shadow tree, read once for as long as its
/// stylesheets stay as they are.
pub struct Computed {
    sheets: Vec<Arc<Index>>,
    /// For a shadow tree: its host, and the styles of the tree that is in.
    outer: Option<(NodeKey, Rc<Computed>)>,
    viewport: (u32, u32),
    /// What was worked out for elements of the document as it was at
    /// `version`.
    version: Cell<u64>,
    /// What is around each element, for passing over rules.
    arounds: RefCell<Map<NodeKey, Around>>,
    /// What the rules alone say, and then with the inline style.
    ruled: RefCell<Map<NodeKey, Rc<Ruled>>>,
    matched: RefCell<Map<NodeKey, Rc<Matched>>>,
    values: RefCell<Map<NodeKey, Values>>,
    /// Where a property was found for an element, here or further out.
    found: RefCell<Map<Asked, Option<Found>>>,
    /// What was answered.
    answers: RefCell<Map<Asked, Arc<str>>>,
}

/// Stylesheets read before, by their text, so that one that changes is the
/// only one read again.
#[derive(Default)]
pub struct Read(HashMap<String, Arc<Index>>);

/// What an element is asked about in: the document, and how an address in a
/// style is written out.
pub struct Setting<'a> {
    pub document: &'a Document,
    pub address: &'a dyn Fn(&str) -> String,
}

/// Empty a map. To clear one takes as long as it has room, which for the
/// little that is in it between two writes would be most of the work.
fn wipe<K, V>(map: &mut Map<K, V>) {
    if map.capacity() > 64 && map.capacity() / 8 > map.len() {
        *map = Map::default();
    } else {
        map.clear();
    }
}

impl Computed {
    /// Read the stylesheets below `root`.
    pub fn of(
        document: &Document,
        root: NodeKey,
        viewport: (u32, u32),
        sources: &Sources<'_>,
        read: &mut Read,
        outer: Option<(NodeKey, Rc<Computed>)>,
    ) -> Self {
        // One that a script keeps changing leaves many behind.
        if read.0.len() > MAX_READ {
            read.0.clear();
        }
        let mut sheets = Vec::new();
        let texts = crate::style::texts(document, root, viewport, sources);
        if texts.iter().any(|css| {
            css.as_deref()
                .is_none_or(|css| css.contains("@layer") || css.contains("@import"))
        }) {
            // Layers are ranked across all of the sheets.
            sheets.push(Arc::new(Index::all(document, root, viewport, sources)));
        } else {
            let mut kept = HashMap::new();
            for css in texts.into_iter().flatten() {
                let index = read
                    .0
                    .remove(&*css)
                    .or_else(|| kept.get(&*css).cloned())
                    .unwrap_or_else(|| Arc::new(Index::whole(&css, viewport)));
                sheets.push(index.clone());
                kept.insert(css.into_owned(), index);
            }
            read.0.extend(kept);
        }
        Self {
            sheets,
            outer,
            viewport,
            version: Cell::new(0),
            arounds: RefCell::default(),
            ruled: RefCell::default(),
            matched: RefCell::default(),
            values: RefCell::default(),
            found: RefCell::default(),
            answers: RefCell::default(),
        }
    }

    /// Forget what was worked out, if the document has changed since in a
    /// way that counts.
    fn refresh(&self, document: &Document) {
        let before = self.version.replace(document.version());
        if before != document.version() {
            let mut forget = true;
            if let Some(changes) = document.quiet_since(before) {
                forget = false;
                for (key, name) in changes {
                    let asked = self.sheets.iter().any(|sheet| sheet.asks_about(name));
                    if asked {
                        forget = true;
                        break;
                    }
                    if &**name == "style" {
                        self.inline_changed(document, key);
                    }
                }
            }
            if forget {
                wipe(&mut self.arounds.borrow_mut());
                wipe(&mut self.ruled.borrow_mut());
                wipe(&mut self.matched.borrow_mut());
                wipe(&mut self.values.borrow_mut());
                wipe(&mut self.found.borrow_mut());
                wipe(&mut self.answers.borrow_mut());
            }
        }
        if let Some((_, outer)) = &self.outer {
            outer.refresh(document);
        }
    }

    /// The element around this one, through the host of a shadow tree, and
    /// the styles that are for it.
    fn around(&self, document: &Document, key: NodeKey) -> Option<(&Self, NodeKey)> {
        let parent = document.parent(key)?;
        if document.is_element(parent) {
            return Some((self, parent));
        }
        self.outer.as_ref().map(|(host, outer)| (&**outer, *host))
    }

    /// What is around an element, from the nearest it is known for.
    fn arounds(&self, document: &Document, key: NodeKey) -> Around {
        let mut arounds = self.arounds.borrow_mut();
        let mut unknown = Vec::new();
        let mut around = Around::default();
        let mut at = Some(key);
        while let Some(key) = at {
            if let Some(known) = arounds.get(&key) {
                around = *known;
                break;
            }
            unknown.push(key);
            at = document.parent(key).filter(|key| document.is_element(*key));
        }
        let mut parent = at;
        for key in unknown.into_iter().rev() {
            if let Some(parent) = parent {
                around = around.and(document, parent);
            }
            arounds.insert(key, around);
            parent = Some(key);
        }
        around
    }

    fn inline_changed(&self, document: &Document, key: NodeKey) {
        wipe(&mut self.found.borrow_mut());
        wipe(&mut self.answers.borrow_mut());
        let before = self.matched.borrow_mut().remove(&key);
        let sets = before.is_some_and(|before| !before.customs.is_empty())
            || document
                .attribute(key, "style")
                .is_some_and(|style| style.contains("--"));
        if sets {
            // What is inside may use the custom properties.
            wipe(&mut self.values.borrow_mut());
        } else {
            self.values.borrow_mut().remove(&key);
        }
    }

    /// What the rules say of the element, the winning declarations last.
    fn ruled(&self, document: &Document, key: NodeKey) -> Rc<Ruled> {
        if let Some(known) = self.ruled.borrow().get(&key) {
            return known.clone();
        }
        let mut found: Vec<(crate::style::Priority, usize, Declared)> = Vec::new();
        if let Some(name) = document.local_name(key) {
            let around = self.arounds(document, key);
            for (at, sheet) in self.sheets.iter().enumerate() {
                sheet.each(document, key, name, &around, |rule| {
                    for declared in rule.all.iter() {
                        found.push((rule.rank(declared.important), at, declared.clone()));
                    }
                });
            }
        }
        // The order in a sheet counts after the sheet the rule is in.
        found.sort_by_key(|((important, _, layer, specificity, order), sheet, _)| {
            (*important, *layer, *specificity, *sheet, *order)
        });
        let found = Rc::new(found.into_iter().map(|(.., declared)| declared).collect());
        self.ruled.borrow_mut().insert(key, Rc::clone(&found));
        found
    }

    fn matched(&self, document: &Document, key: NodeKey) -> Rc<Matched> {
        if let Some(known) = self.matched.borrow().get(&key) {
            return known.clone();
        }
        let ruled = self.ruled(document, key);
        let mut inline = Vec::new();
        if let Some(style) = document.attribute(key, "style") {
            for part in split(style, b';') {
                declare(part, &mut inline);
            }
        }
        // The inline style wins over a rule as important.
        let mut matched = Matched::default();
        for important in [false, true] {
            for declared in ruled.iter().chain(&inline) {
                if declared.important != important {
                    continue;
                }
                if declared.name.starts_with("--") {
                    let value = declared.value.clone();
                    matched.customs.insert(declared.name.clone(), value);
                } else {
                    matched.others.push(declared.clone());
                }
            }
        }
        let matched = Rc::new(matched);
        self.matched.borrow_mut().insert(key, matched.clone());
        matched
    }

    /// The longhands declared for the element, by the last that says each.
    fn values(&self, setting: &Setting<'_>, key: NodeKey) -> Values {
        if let Some(known) = self.values.borrow().get(&key) {
            return known.clone();
        }
        let matched = self.matched(setting.document, key);
        let mut values = Map::default();
        for declared in &matched.others {
            if !declared.open {
                values.insert(declared.name.clone(), declared.value.clone());
                continue;
            }
            // What refers to nothing is as if it were not said.
            let value = self.substitute(setting, key, &declared.value, 0);
            let value = value.as_deref().map_or("unset", str::trim);
            expand(&declared.name, value, &mut |name, value| {
                if acceptable(name, &value) {
                    values.insert(name.into(), value.into());
                }
            });
        }
        let values = Rc::new(values);
        self.values.borrow_mut().insert(key, values.clone());
        values
    }

    /// What a custom property comes to, from the element or the nearest
    /// around it that sets it.
    fn custom(
        &self,
        setting: &Setting<'_>,
        key: NodeKey,
        name: &str,
        depth: usize,
    ) -> Option<String> {
        let mut at = Some((self, key));
        while let Some((styles, key)) = at {
            if let Some(value) = styles.matched(setting.document, key).customs.get(name) {
                match value.to_ascii_lowercase().as_str() {
                    "initial" => return None,
                    "inherit" | "unset" | "revert" | "revert-layer" => {}
                    _ if has_variable(value) => {
                        return styles.substitute(setting, key, value, depth);
                    }
                    _ => return Some(value.to_string()),
                }
            }
            at = styles.around(setting.document, key);
        }
        None
    }

    /// A value with its `var()`s written out.
    fn substitute(
        &self,
        setting: &Setting<'_>,
        key: NodeKey,
        value: &str,
        depth: usize,
    ) -> Option<String> {
        if depth > MAX_VARIABLES {
            return None;
        }
        let mut whole = String::new();
        let mut rest = value;
        while let Some(start) = variable(rest) {
            whole.push_str(&rest[..start]);
            let inside = &rest[start + 4..];
            let end = close(inside);
            let (name, fallback) = match inside[..end].split_once(',') {
                Some((name, fallback)) => (name, Some(fallback)),
                None => (&inside[..end], None),
            };
            match self.custom(setting, key, name.trim(), depth + 1) {
                Some(value) => whole.push_str(&value),
                None => whole.push_str(self.substitute(setting, key, fallback?, depth + 1)?.trim()),
            }
            if whole.len() > MAX_VALUE {
                return None;
            }
            rest = inside.get(end + 1..).unwrap_or_default();
        }
        whole.push_str(rest);
        Some(whole)
    }

    /// What a property of the element comes to, or `None` when there is no
    /// such property.
    pub fn value(&self, setting: &Setting<'_>, key: NodeKey, name: &str) -> Option<Arc<str>> {
        self.refresh(setting.document);
        if name.starts_with("--") {
            return self
                .custom(setting, key, name, 0)
                .map(|value| value.trim().into());
        }
        let name = physical(name);
        if let Some((name, initial, _)) = known(name) {
            if let Some(known) = self.answers.borrow().get(&(key, name)) {
                return Some(known.clone());
            }
            let value: Arc<str> = self.longhand(setting, key, name, initial).into();
            self.answers.borrow_mut().insert((key, name), value.clone());
            return Some(value);
        }
        self.shorthand(setting, key, name)
            .map(Arc::from)
            .or_else(|| {
                // One this does not know is as it was declared.
                self.values(setting, key).get(name).cloned()
            })
    }

    /// Whether the element is displayed, by its own style alone.
    pub fn displayed(&self, setting: &Setting<'_>, key: NodeKey) -> bool {
        self.refresh(setting.document);
        self.said(setting, key, "display").as_deref() != Some("none")
    }

    /// What is declared for the element itself, by the page or the browser.
    fn said(&self, setting: &Setting<'_>, key: NodeKey, name: &str) -> Option<Arc<str>> {
        let own = self.values(setting, key).get(name).cloned();
        match own.as_deref() {
            Some("revert" | "revert-layer") | None => {
                own_style(setting.document, key, name).map(Arc::from)
            }
            _ => own,
        }
    }

    /// The value and the element that says it, following inheritance.
    fn found(
        &self,
        setting: &Setting<'_>,
        key: NodeKey,
        name: &str,
    ) -> Option<(&Self, NodeKey, Arc<str>)> {
        let (name, _, inherits) = known(name)?;
        if let Some(known) = self.found.borrow().get(&(key, name)) {
            let (key, value) = known.clone()?;
            return Some((self, key, value));
        }
        let found = self.seek(setting, key, name, inherits);
        let kept = found.as_ref().map(|(_, key, value)| (*key, value.clone()));
        // What a shadow tree has from outside of it is for its host to say.
        if found
            .as_ref()
            .is_none_or(|(styles, ..)| std::ptr::eq(*styles, self))
        {
            self.found.borrow_mut().insert((key, name), kept);
        }
        found
    }

    fn seek(
        &self,
        setting: &Setting<'_>,
        key: NodeKey,
        name: &'static str,
        inherits: bool,
    ) -> Option<(&Self, NodeKey, Arc<str>)> {
        let mut at = Some((self, key));
        while let Some((styles, around)) = at {
            if around != key
                && inherits
                && let Some(known) = styles.found.borrow().get(&(around, name))
            {
                let (key, value) = known.clone()?;
                return Some((styles, key, value));
            }
            let key = around;
            match styles.said(setting, key, name) {
                Some(value) => match value.to_ascii_lowercase().as_str() {
                    "inherit" => {}
                    "initial" => return None,
                    "unset" | "revert" | "revert-layer" if inherits => {}
                    "unset" | "revert" | "revert-layer" => return None,
                    _ => return Some((styles, key, value)),
                },
                None if !inherits => return None,
                None => {}
            }
            at = styles.around(setting.document, key);
        }
        None
    }

    fn longhand(
        &self,
        setting: &Setting<'_>,
        key: NodeKey,
        name: &'static str,
        initial: &str,
    ) -> String {
        match name {
            "font-size" => return px(self.font_size(setting, key)),
            "display" => return self.display(setting, key),
            "border-top-width"
            | "border-right-width"
            | "border-bottom-width"
            | "border-left-width"
            | "outline-width" => {
                let style = format!("{}style", name.trim_end_matches("width"));
                let drawn = self
                    .found(setting, key, &style)
                    .is_some_and(|(.., style)| !matches!(&*style, "none" | "hidden"));
                if !drawn {
                    return "0px".to_owned();
                }
            }
            _ => {}
        }
        let Some((styles, from, value)) = self.found(setting, key, name) else {
            return if initial == "currentcolor" {
                self.color(setting, key)
            } else {
                initial.to_owned()
            };
        };
        if is_color(name) {
            return match color(&value) {
                Some(color) => color,
                None if value.eq_ignore_ascii_case("currentcolor") && name != "color" => {
                    styles.color(setting, from)
                }
                None if value.eq_ignore_ascii_case("currentcolor") => {
                    styles.around(setting.document, from).map_or_else(
                        || "rgb(0, 0, 0)".to_owned(),
                        |(styles, around)| styles.color(setting, around),
                    )
                }
                None => value.to_string(),
            };
        }
        match name {
            "font-family" => return families(&value),
            "font-weight" => {
                return match &*value {
                    "normal" => "400",
                    "bold" => "700",
                    "bolder" | "lighter" => {
                        let around = styles.around(setting.document, from);
                        let base = around.map_or(400.0, |(styles, around)| {
                            styles
                                .longhand(setting, around, "font-weight", "400")
                                .parse::<f64>()
                                .unwrap_or(400.0)
                        });
                        match (&*value == "bolder", base) {
                            (true, ..350.0) => "400",
                            (true, ..550.0) => "700",
                            (true, _) => "900",
                            (false, ..550.0) => "100",
                            (false, ..750.0) => "400",
                            (false, _) => "700",
                        }
                    }
                    other => other,
                }
                .to_owned();
            }
            "border-top-width"
            | "border-right-width"
            | "border-bottom-width"
            | "border-left-width"
            | "outline-width" => match &*value {
                "thin" => return "1px".to_owned(),
                "medium" => return "3px".to_owned(),
                "thick" => return "5px".to_owned(),
                _ => {}
            },
            "opacity" | "z-index" | "flex-grow" | "flex-shrink" | "order" => {
                return number(&value).map_or_else(|| value.to_string(), written);
            }
            _ => {}
        }
        let size = styles.font_size(setting, from);
        if name == "line-height" {
            // A bare number multiplies the size of the element itself.
            if let Some(times) = number(&value) {
                return px(times * self.font_size(setting, key));
            }
            if let Some(percent) = value.strip_suffix('%').and_then(number) {
                return px(percent / 100.0 * size);
            }
        }
        self.settle(setting, name, &value, size)
    }

    /// The computed `color` of an element.
    fn color(&self, setting: &Setting<'_>, key: NodeKey) -> String {
        let mut at = Some((self, key));
        while let Some((styles, from, value)) =
            at.and_then(|(styles, key)| styles.found(setting, key, "color"))
        {
            if let Some(color) = color(&value) {
                return color;
            }
            if !value.eq_ignore_ascii_case("currentcolor") {
                return value.to_string();
            }
            at = styles.around(setting.document, from);
        }
        "rgb(0, 0, 0)".to_owned()
    }

    fn display(&self, setting: &Setting<'_>, key: NodeKey) -> String {
        let value = self.found(setting, key, "display").map_or_else(
            || "inline".to_owned(),
            |(.., value)| value.to_ascii_lowercase(),
        );
        let block = match value.as_str() {
            "inline" | "inline-block" | "table-cell" | "table-row" | "table-caption"
            | "table-row-group" | "table-header-group" | "table-footer-group" | "table-column"
            | "table-column-group" => "block",
            "inline-flex" => "flex",
            "inline-grid" => "grid",
            "inline-table" => "table",
            _ => return value,
        };
        let is = |(styles, key): (&Self, NodeKey), name: &str, values: &[&str]| {
            styles
                .found(setting, key, name)
                .is_some_and(|(.., value)| values.contains(&&*value))
        };
        let boxed = setting.document.parent(key) == Some(setting.document.document_node())
            || is((self, key), "position", &["absolute", "fixed"])
            || is(
                (self, key),
                "float",
                &["left", "right", "inline-start", "inline-end"],
            )
            || self.around(setting.document, key).is_some_and(|around| {
                is(
                    around,
                    "display",
                    &["flex", "inline-flex", "grid", "inline-grid"],
                )
            });
        if boxed { block.to_owned() } else { value }
    }

    /// The size of an element's text, in pixels.
    fn font_size(&self, setting: &Setting<'_>, key: NodeKey) -> f64 {
        self.font_size_in(setting, key, 0)
    }

    /// The same, for `depth` elements inside it whose sizes are sums of it.
    fn font_size_in(&self, setting: &Setting<'_>, key: NodeKey, depth: usize) -> f64 {
        let mut times = 1.0;
        let mut at = Some((self, key));
        while let Some((styles, from, value)) =
            at.and_then(|(styles, key)| styles.found(setting, key, "font-size"))
        {
            let value = value.to_ascii_lowercase();
            at = styles.around(setting.document, from);
            let absolute = match value.as_str() {
                "xx-small" => 9.0,
                "x-small" => 10.0,
                "small" => 13.0,
                "medium" => 16.0,
                "large" => 18.0,
                "x-large" => 24.0,
                "xx-large" => 32.0,
                "xxx-large" => 48.0,
                "smaller" => {
                    times /= 1.2;
                    continue;
                }
                "larger" => {
                    times *= 1.2;
                    continue;
                }
                _ => {
                    if let Some(by) = value.strip_suffix('%').and_then(number) {
                        times *= by / 100.0;
                        continue;
                    }
                    let Some((amount, unit)) = dimension(&value) else {
                        let around = || match at {
                            Some((styles, key)) if depth < MAX_SUMS => {
                                Some(styles.font_size_in(setting, key, depth + 1))
                            }
                            Some(_) => None,
                            None => Some(16.0),
                        };
                        let length = |amount: f64, unit: &str| match unit {
                            "" => Some(amount),
                            "%" => Some(amount / 100.0 * around()?),
                            "em" => Some(amount * around()?),
                            "ex" | "ch" => Some(amount / 2.0 * around()?),
                            "rem" if at.is_none() => Some(amount * 16.0),
                            "rem" => Some(amount * styles.root(setting)),
                            _ => self.pixels(amount, unit),
                        };
                        match worked_out(&value, &length) {
                            Some(pixels) => return pixels.max(0.0) * times,
                            // One this cannot tell is as the size around it.
                            None => continue,
                        }
                    };
                    match unit {
                        "em" => {
                            times *= amount;
                            continue;
                        }
                        "ex" | "ch" => {
                            times *= amount / 2.0;
                            continue;
                        }
                        "rem" if at.is_none() => amount * 16.0,
                        "rem" => amount * styles.root(setting),
                        _ => match self.pixels(amount, unit) {
                            Some(pixels) => pixels,
                            None => continue,
                        },
                    }
                }
            };
            return absolute * times;
        }
        16.0 * times
    }

    /// A length in pixels, when its unit does not depend on an element.
    fn pixels(&self, amount: f64, unit: &str) -> Option<f64> {
        let (width, height) = (f64::from(self.viewport.0), f64::from(self.viewport.1));
        Some(match unit {
            "px" => amount,
            "pt" => amount * 4.0 / 3.0,
            "pc" => amount * 16.0,
            "in" => amount * 96.0,
            "cm" => amount * 96.0 / 2.54,
            "mm" => amount * 96.0 / 25.4,
            "q" => amount * 96.0 / 101.6,
            "vw" | "svw" | "lvw" | "dvw" | "vi" => amount * width / 100.0,
            "vh" | "svh" | "lvh" | "dvh" | "vb" => amount * height / 100.0,
            "vmin" => amount * width.min(height) / 100.0,
            "vmax" => amount * width.max(height) / 100.0,
            _ => return None,
        })
    }

    /// A value as browsers write it: lengths in pixels, times in seconds,
    /// colors as `rgb()` and addresses in full.
    fn settle(&self, setting: &Setting<'_>, name: &str, value: &str, size: f64) -> String {
        let mut whole = String::with_capacity(value.len());
        let bytes = value.as_bytes();
        let mut at = 0;
        while at < bytes.len() {
            let byte = bytes[at];
            if matches!(byte, b'"' | b'\'') {
                let end = value[at + 1..]
                    .find(byte as char)
                    .map_or(value.len(), |end| at + end + 2);
                whole.push('"');
                whole.push_str(value[at + 1..end].trim_end_matches(byte as char));
                whole.push('"');
                at = end;
                continue;
            }
            let word = value[at..]
                .find(|c: char| c.is_whitespace() || matches!(c, ',' | '(' | ')' | '/' | '*'))
                .map_or(value.len(), |end| at + end);
            if word == at {
                let next = value[at..].chars().next().unwrap_or(' ');
                whole.push(next);
                at += next.len_utf8();
                continue;
            }
            let text = &value[at..word];
            if bytes.get(word) == Some(&b'(') {
                let end = (word + 1 + close(&value[word + 1..]) + 1).min(value.len());
                let call = &value[at..end];
                if text.eq_ignore_ascii_case("url") {
                    let inside = call[4..].trim_end_matches(')').trim();
                    let inside = inside.trim_matches(['"', '\'']);
                    whole.push_str("url(\"");
                    whole.push_str(&(setting.address)(inside));
                    whole.push_str("\")");
                    at = end;
                    continue;
                }
                if let Some(color) = color(call) {
                    whole.push_str(&color);
                    at = end;
                    continue;
                }
            }
            at = word;
            if let Some((amount, unit)) = dimension(text) {
                let unit = unit.to_ascii_lowercase();
                let pixels = match unit.as_str() {
                    "em" => Some(amount * size),
                    "ex" | "ch" => Some(amount * size / 2.0),
                    "ms" => {
                        whole.push_str(&written(amount / 1000.0));
                        whole.push('s');
                        continue;
                    }
                    "s" => {
                        whole.push_str(&written(amount));
                        whole.push('s');
                        continue;
                    }
                    "rem" => Some(amount * self.root(setting)),
                    unit => self.pixels(amount, unit),
                };
                if let Some(pixels) = pixels {
                    whole.push_str(&px(pixels));
                    continue;
                }
            } else if let Some(amount) = number(text) {
                whole.push_str(&written(amount));
                if amount == 0.0 && takes_length(name) {
                    whole.push_str("px");
                }
                continue;
            } else if text.starts_with('#')
                && let Some(color) = color(text)
            {
                whole.push_str(&color);
                continue;
            }
            whole.push_str(text);
        }
        whole
    }

    /// The size of the document element's text, for `rem`.
    fn root(&self, setting: &Setting<'_>) -> f64 {
        if let Some((_, outer)) = &self.outer {
            return outer.root(setting);
        }
        let document = setting.document;
        document
            .children(document.document_node())
            .find(|child| document.is_element(*child))
            .map_or(16.0, |root| self.font_size(setting, root))
    }

    /// A shorthand, from its longhands.
    fn shorthand(&self, setting: &Setting<'_>, key: NodeKey, name: &str) -> Option<String> {
        let get = |name: &str| {
            self.value(setting, key, name)
                .map_or_else(String::new, |value| value.to_string())
        };
        let sides = |before: &str, after: &str| {
            four(
                ["top", "right", "bottom", "left"]
                    .map(|side| get(&format!("{before}{side}{after}"))),
            )
        };
        let line = |side: &str| {
            let part = |part: &str| get(&format!("{side}-{part}"));
            format!("{} {} {}", part("width"), part("style"), part("color"))
        };
        Some(match name {
            "margin" => sides("margin-", ""),
            "padding" => sides("padding-", ""),
            "inset" => sides("", ""),
            "border-width" => sides("border-", "-width"),
            "border-style" => sides("border-", "-style"),
            "border-color" => sides("border-", "-color"),
            "border-radius" => four(
                ["top-left", "top-right", "bottom-right", "bottom-left"]
                    .map(|corner| get(&format!("border-{corner}-radius"))),
            ),
            "border-top" | "border-right" | "border-bottom" | "border-left" => line(name),
            "outline" => format!(
                "{} {} {}",
                get("outline-color"),
                get("outline-style"),
                get("outline-width")
            ),
            "border" => {
                let first = line("border-top");
                if ["border-right", "border-bottom", "border-left"]
                    .iter()
                    .any(|side| line(side) != first)
                {
                    return Some(String::new());
                }
                first
            }
            "overflow" => two(get("overflow-x"), get("overflow-y")),
            "gap" => two(get("row-gap"), get("column-gap")),
            "flex" => format!(
                "{} {} {}",
                get("flex-grow"),
                get("flex-shrink"),
                get("flex-basis")
            ),
            "flex-flow" => format!("{} {}", get("flex-direction"), get("flex-wrap")),
            "list-style" => format!(
                "{} {} {}",
                get("list-style-position"),
                get("list-style-image"),
                get("list-style-type")
            ),
            "text-decoration" => format!(
                "{} {} {}",
                get("text-decoration-line"),
                get("text-decoration-style"),
                get("text-decoration-color")
            )
            .replace(" solid", ""),
            "background-position" => format!(
                "{} {}",
                get("background-position-x"),
                get("background-position-y")
            ),
            "background" => format!(
                "{} {} {} {} {} / {} {} {}",
                get("background-color"),
                get("background-image"),
                get("background-repeat"),
                get("background-attachment"),
                get("background-position"),
                get("background-size"),
                get("background-origin"),
                get("background-clip"),
            ),
            "transition" => {
                format!(
                    "{} {} {} {}",
                    get("transition-property"),
                    get("transition-duration"),
                    get("transition-timing-function"),
                    get("transition-delay")
                )
            }
            "animation" => get("animation-name"),
            "font" => {
                let mut whole = String::new();
                for (name, usual) in [("font-style", "normal"), ("font-weight", "400")] {
                    let value = get(name);
                    if value != usual {
                        whole.push_str(&value);
                        whole.push(' ');
                    }
                }
                whole.push_str(&get("font-size"));
                let height = get("line-height");
                if height != "normal" {
                    whole.push_str(" / ");
                    whole.push_str(&height);
                }
                whole.push(' ');
                whole.push_str(&get("font-family"));
                whole
            }
            _ => return None,
        })
    }

    /// The custom properties and unknown ones the element's own style has,
    /// after those of [`names`].
    pub fn others(&self, setting: &Setting<'_>, key: NodeKey) -> Vec<String> {
        self.refresh(setting.document);
        let mut names: Vec<String> = Vec::new();
        let document = setting.document;
        for (styles, key) in std::iter::successors(Some((self, key)), |(styles, key)| {
            styles.around(document, *key)
        }) {
            names.extend(
                styles
                    .matched(setting.document, key)
                    .customs
                    .keys()
                    .map(|name| name.to_string()),
            );
        }
        names.sort();
        names.dedup();
        names
    }
}

/// The properties every element has, as CSS spells them, in order.
pub fn names() -> impl ExactSizeIterator<Item = &'static str> {
    KNOWN.iter().map(|(name, ..)| *name)
}

/// Whether a value may stand, for the properties whose bad values are
/// common in the wild.
fn acceptable(name: &str, value: &str) -> bool {
    if value.is_empty() || value.contains(['{', '}']) {
        return false;
    }
    if matches!(
        value,
        "inherit" | "initial" | "unset" | "revert" | "revert-layer"
    ) {
        return true;
    }
    match name {
        "display" => {
            crate::style::is_display(
                value
                    .split_ascii_whitespace()
                    .next()
                    .unwrap_or_default()
                    .to_ascii_lowercase()
                    .as_str(),
            ) || value.eq_ignore_ascii_case("none")
        }
        "visibility" => ["visible", "hidden", "collapse"]
            .iter()
            .any(|known| value.eq_ignore_ascii_case(known)),
        _ if is_color(name) => {
            value.eq_ignore_ascii_case("currentcolor")
                || value.eq_ignore_ascii_case("auto")
                || value.contains('(')
                || color(value).is_some()
        }
        _ => true,
    }
}

fn has_variable(value: &str) -> bool {
    variable(value).is_some()
}

/// Where the first `var(` starts.
fn variable(value: &str) -> Option<usize> {
    value
        .as_bytes()
        .windows(4)
        .position(|word| word.eq_ignore_ascii_case(b"var("))
}

/// Where the parenthesis around `inside` closes, or its end.
fn close(inside: &str) -> usize {
    let mut depth = 0usize;
    let mut quote = 0u8;
    for (at, byte) in inside.bytes().enumerate() {
        match byte {
            _ if quote != 0 => {
                if byte == quote {
                    quote = 0;
                }
            }
            b'"' | b'\'' => quote = byte,
            b'(' => depth += 1,
            b')' if depth == 0 => return at,
            b')' => depth -= 1,
            _ => {}
        }
    }
    inside.len()
}

fn number(text: &str) -> Option<f64> {
    // `parse` also takes words, as `inf`.
    text.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '.' | '-' | '+'))
        .then(|| text.parse().ok())?
        .filter(|number: &f64| number.is_finite())
}

/// A number and its unit.
fn dimension(text: &str) -> Option<(f64, &str)> {
    let start = text
        .trim_end_matches(|c: char| c.is_ascii_alphabetic())
        .len();
    (start < text.len())
        .then(|| Some((number(&text[..start])?, &text[start..])))
        .flatten()
}

/// What a `calc()`, `min()`, `max()` or `clamp()` comes to, given what a
/// number with a unit does. `None` for what is none of these.
fn worked_out(text: &str, length: &dyn Fn(f64, &str) -> Option<f64>) -> Option<f64> {
    let mut sum = Sum {
        rest: text,
        length,
        depth: 0,
    };
    let value = sum.one()?;
    (sum.rest.trim().is_empty() && value.is_finite()).then_some(value)
}

/// A sum being read.
struct Sum<'a> {
    rest: &'a str,
    length: &'a dyn Fn(f64, &str) -> Option<f64>,
    depth: usize,
}

impl Sum<'_> {
    fn take(&mut self, wanted: char) -> bool {
        let rest = self.rest.trim_start().strip_prefix(wanted);
        self.rest = rest.unwrap_or(self.rest);
        rest.is_some()
    }

    /// Terms with `+` and `-` between them, each with space around it.
    fn added(&mut self) -> Option<f64> {
        let mut value = self.multiplied()?;
        loop {
            if self.take('+') {
                value += self.multiplied()?;
            } else if self.take('-') {
                value -= self.multiplied()?;
            } else {
                return Some(value);
            }
        }
    }

    fn multiplied(&mut self) -> Option<f64> {
        let mut value = self.one()?;
        loop {
            if self.take('*') {
                value *= self.one()?;
            } else if self.take('/') {
                value /= self.one()?;
            } else {
                return Some(value);
            }
        }
    }

    fn one(&mut self) -> Option<f64> {
        self.rest = self.rest.trim_start();
        let named = self
            .rest
            .find(|c: char| !c.is_ascii_alphabetic())
            .unwrap_or(self.rest.len());
        let (name, after) = self.rest.split_at(named);
        if let Some(inside) = after.strip_prefix('(') {
            if self.depth >= MAX_SUMS {
                return None;
            }
            self.depth += 1;
            self.rest = inside;
            let mut values = vec![self.added()?];
            while self.take(',') {
                values.push(self.added()?);
            }
            if !self.take(')') {
                return None;
            }
            self.depth -= 1;
            return match (name, values.as_slice()) {
                ("" | "calc", [value]) => Some(*value),
                ("min", values) => values.iter().copied().reduce(f64::min),
                ("max", values) => values.iter().copied().reduce(f64::max),
                ("clamp", [low, value, high]) => Some(value.min(*high).max(*low)),
                _ => None,
            };
        }
        let digits = self
            .rest
            .char_indices()
            .find(|(at, c)| {
                !(c.is_ascii_digit() || *c == '.' || *at == 0 && matches!(c, '-' | '+'))
            })
            .map_or(self.rest.len(), |(at, _)| at);
        let (amount, after) = self.rest.split_at(digits);
        let amount = number(amount)?;
        let unit = after
            .find(|c: char| !(c.is_ascii_alphabetic() || c == '%'))
            .unwrap_or(after.len());
        let (unit, rest) = after.split_at(unit);
        self.rest = rest;
        (self.length)(amount, unit)
    }
}

fn written(number: f64) -> String {
    let rounded = (number * 1e4).round() / 1e4;
    // No minus before nothing.
    format!("{}", if rounded == 0.0 { 0.0 } else { rounded })
}

fn px(number: f64) -> String {
    format!("{}px", written(number))
}

fn two(first: String, second: String) -> String {
    if first == second {
        first
    } else {
        format!("{first} {second}")
    }
}

/// Four sides, in as few words as say them.
fn four([top, right, bottom, left]: [String; 4]) -> String {
    if right != left {
        format!("{top} {right} {bottom} {left}")
    } else if top != bottom {
        format!("{top} {right} {bottom}")
    } else {
        two(top, right)
    }
}

fn families(value: &str) -> String {
    let families: Vec<String> = split(value, b',')
        .map(|family| {
            let family = family.trim();
            match family.strip_prefix('\'') {
                Some(rest) => format!("\"{}\"", rest.trim_end_matches('\'')),
                None => family.to_owned(),
            }
        })
        .collect();
    families.join(", ")
}

fn is_color(name: &str) -> bool {
    name.ends_with("color") || matches!(name, "fill" | "stroke")
}

/// A color as `rgb()` or `rgba()`, if it is one that can be written so.
pub fn color(value: &str) -> Option<String> {
    let value = value.trim();
    let lower = value.to_ascii_lowercase();
    if lower == "transparent" {
        return Some("rgba(0, 0, 0, 0)".to_owned());
    }
    let (r, g, b, alpha) = if let Some(hash) = lower.strip_prefix('#') {
        let (r, g, b, alpha) = cssparser::color::parse_hash_color(hash.as_bytes()).ok()?;
        (r, g, b, alpha)
    } else if let Some((function, inside)) = lower.split_once('(') {
        let inside = inside.strip_suffix(')')?;
        let parts: Vec<&str> = inside
            .split(|c: char| c.is_whitespace() || matches!(c, ',' | '/'))
            .filter(|part| !part.is_empty())
            .collect();
        if !matches!(parts.len(), 3 | 4) {
            return None;
        }
        let share = |part: &str, whole: f64| match part.strip_suffix('%') {
            Some(percent) => number(percent).map(|percent| percent / 100.0 * whole),
            None if part == "none" => Some(0.0),
            None => number(part),
        };
        let alpha = match parts.get(3) {
            Some(alpha) => share(alpha, 1.0)?.clamp(0.0, 1.0) as f32,
            None => 1.0,
        };
        let byte = |value: f64| value.round().clamp(0.0, 255.0) as u8;
        match function {
            "rgb" | "rgba" => (
                byte(share(parts[0], 255.0)?),
                byte(share(parts[1], 255.0)?),
                byte(share(parts[2], 255.0)?),
                alpha,
            ),
            "hsl" | "hsla" => {
                let hue = match dimension(parts[0]) {
                    Some((turn, "turn")) => turn * 360.0,
                    Some((radians, "rad")) => radians.to_degrees(),
                    Some((degrees, "deg")) => degrees,
                    Some((grads, "grad")) => grads * 0.9,
                    Some(_) => return None,
                    None => number(parts[0])?,
                }
                .rem_euclid(360.0);
                let part = |part: &str| {
                    number(part.trim_end_matches('%')).map(|n| (n / 100.0).clamp(0.0, 1.0))
                };
                let (saturation, light) = (part(parts[1])?, part(parts[2])?);
                let at = |n: f64| {
                    let k = (n + hue / 30.0) % 12.0;
                    let a = saturation * light.min(1.0 - light);
                    byte((light - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)) * 255.0)
                };
                (at(0.0), at(8.0), at(4.0), alpha)
            }
            _ => return None,
        }
    } else {
        let (r, g, b) = cssparser::color::parse_named_color(&lower).ok()?;
        (r, g, b, 1.0)
    };
    Some(if alpha >= 1.0 {
        format!("rgb({r}, {g}, {b})")
    } else {
        // Browsers keep an alpha as a byte, and write two digits if they
        // are enough to say which.
        let byte = (f64::from(alpha) * 255.0).round();
        let short = (byte / 255.0 * 100.0).round() / 100.0;
        let alpha = if (short * 255.0).round() == byte {
            short
        } else {
            (byte / 255.0 * 1000.0).round() / 1000.0
        };
        format!("rgba({r}, {g}, {b}, {alpha})")
    })
}

/// A logical name as the physical one it is in left-to-right text.
fn physical(name: &str) -> &str {
    match name {
        "margin-inline-start" => "margin-left",
        "margin-inline-end" => "margin-right",
        "margin-block-start" => "margin-top",
        "margin-block-end" => "margin-bottom",
        "padding-inline-start" => "padding-left",
        "padding-inline-end" => "padding-right",
        "padding-block-start" => "padding-top",
        "padding-block-end" => "padding-bottom",
        "inset-inline-start" => "left",
        "inset-inline-end" => "right",
        "inset-block-start" => "top",
        "inset-block-end" => "bottom",
        "inline-size" => "width",
        "block-size" => "height",
        "word-wrap" => "overflow-wrap",
        "grid-gap" => "gap",
        "grid-row-gap" => "row-gap",
        "grid-column-gap" => "column-gap",
        "-webkit-user-select" => "user-select",
        "-webkit-transform" => "transform",
        "-webkit-box-sizing" => "box-sizing",
        "-webkit-appearance" => "appearance",
        "-webkit-transition" => "transition",
        "-webkit-animation" => "animation",
        "-webkit-animation-name" => "animation-name",
        "-webkit-filter" => "filter",
        "-webkit-backdrop-filter" => "backdrop-filter",
        other => other,
    }
}

const SIDES: [&str; 4] = ["top", "right", "bottom", "left"];

/// Write a declaration out as the longhands it sets.
fn expand(name: &str, value: &str, put: &mut dyn FnMut(&str, String)) {
    let name = physical(name);
    if known(name).is_some() {
        return put(name, value.to_owned());
    }
    let value = &value.replace(['\n', '\t', '\r'], " ");
    let words: Vec<&str> = split(value, b' ').filter(|word| !word.is_empty()).collect();
    let Some(&first) = words.first() else {
        return;
    };
    let wide = words.len() == 1
        && matches!(
            first,
            "inherit" | "initial" | "unset" | "revert" | "revert-layer"
        );
    // One to four words, for the sides in turn.
    let quarter = |at: usize| match (at, words.len()) {
        (3, 4) => words[3],
        (2 | 3, 3..) if at == 2 => words[2],
        (1 | 3, 2..) => words[1],
        _ => first,
    };
    let line = |side: &str, put: &mut dyn FnMut(&str, String)| {
        let (mut width, mut style, mut color) = ("medium", "none", "currentcolor");
        for word in words.iter().copied() {
            if wide {
                (width, style, color) = (word, word, word);
            } else if is_line(word) {
                style = word;
            } else if matches!(word, "thin" | "medium" | "thick")
                || word.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '.' | '-' | '+'))
                || word.starts_with("calc(")
            {
                width = word;
            } else {
                color = word;
            }
        }
        put(&format!("{side}-width"), width.to_owned());
        put(&format!("{side}-style"), style.to_owned());
        put(&format!("{side}-color"), color.to_owned());
    };
    match name {
        "margin" | "padding" | "inset" => {
            for (at, side) in SIDES.iter().enumerate() {
                let side = if name == "inset" {
                    (*side).to_owned()
                } else {
                    format!("{name}-{side}")
                };
                put(&side, quarter(at).to_owned());
            }
        }
        "margin-inline" | "margin-block" | "padding-inline" | "padding-block" | "inset-inline"
        | "inset-block" => {
            let start = format!("{name}-start");
            let end = format!("{name}-end");
            put(physical(&start), first.to_owned());
            put(physical(&end), words.get(1).unwrap_or(&first).to_string());
        }
        "border-width" | "border-style" | "border-color" => {
            let part = &name["border-".len()..];
            for (at, side) in SIDES.iter().enumerate() {
                put(&format!("border-{side}-{part}"), quarter(at).to_owned());
            }
        }
        "border-radius" => {
            let corners = ["top-left", "top-right", "bottom-right", "bottom-left"];
            for (at, corner) in corners.iter().enumerate() {
                if !words.contains(&"/") {
                    put(&format!("border-{corner}-radius"), quarter(at).to_owned());
                }
            }
        }
        "border" => {
            for side in SIDES {
                line(&format!("border-{side}"), put);
            }
        }
        "border-top" | "border-right" | "border-bottom" | "border-left" | "outline" => {
            line(name, put);
        }
        "overflow" => {
            put("overflow-x", first.to_owned());
            put("overflow-y", words.get(1).unwrap_or(&first).to_string());
        }
        "gap" => {
            put("row-gap", first.to_owned());
            put("column-gap", words.get(1).unwrap_or(&first).to_string());
        }
        "background-position" => {
            let mut across = "0%";
            let mut down = "0%";
            match words.as_slice() {
                [one] if wide => (across, down) = (one, one),
                [one @ ("top" | "bottom")] => (across, down) = ("center", one),
                [one] => (across, down) = (one, "center"),
                [one @ ("top" | "bottom"), two] => (across, down) = (two, one),
                [one, two, ..] => (across, down) = (one, two),
                [] => {}
            }
            let place = |word: &str| {
                match word {
                    "left" | "top" => "0%",
                    "center" => "50%",
                    "right" | "bottom" => "100%",
                    other => other,
                }
                .to_owned()
            };
            put("background-position-x", place(across));
            put("background-position-y", place(down));
        }
        "background" => background(value, wide, put),
        "flex" => {
            let (grow, shrink, basis) = match words.as_slice() {
                [word] if wide => (*word, *word, *word),
                ["none"] => ("0", "0", "auto"),
                ["auto"] => ("1", "1", "auto"),
                [grow] if number(grow).is_some() => (*grow, "1", "0%"),
                [basis] => ("1", "1", *basis),
                [grow, shrink] if number(shrink).is_some() => (*grow, *shrink, "0%"),
                [grow, basis] => (*grow, "1", *basis),
                [grow, shrink, basis, ..] => (*grow, *shrink, *basis),
                [] => return,
            };
            put("flex-grow", grow.to_owned());
            put("flex-shrink", shrink.to_owned());
            put("flex-basis", basis.to_owned());
        }
        "flex-flow" => {
            let turned = |word: &&&str| word.contains("wrap");
            let way = words.iter().find(|word| !turned(word));
            put("flex-direction", way.unwrap_or(&"row").to_string());
            put(
                "flex-wrap",
                words.iter().find(turned).unwrap_or(&"nowrap").to_string(),
            );
        }
        "list-style" => {
            let (mut kind, mut image, mut place) = ("disc", "none", "outside");
            for word in &words {
                match *word {
                    word if wide => (kind, image, place) = (word, word, word),
                    "inside" | "outside" => place = word,
                    word if word.starts_with("url(") => image = word,
                    word => kind = word,
                }
            }
            put("list-style-type", kind.to_owned());
            put("list-style-image", image.to_owned());
            put("list-style-position", place.to_owned());
        }
        "text-decoration" => {
            let (mut lines, mut style, mut color) = (Vec::new(), "solid", "currentcolor");
            for word in &words {
                match *word {
                    word if wide => {
                        (lines, style, color) = (vec![word], word, word);
                    }
                    "none" | "underline" | "overline" | "line-through" | "blink" => {
                        lines.push(word);
                    }
                    "solid" | "double" | "dotted" | "dashed" | "wavy" => style = word,
                    word if color_word(word) => color = word,
                    _ => {}
                }
            }
            if lines.is_empty() {
                lines.push("none");
            }
            put("text-decoration-line", lines.join(" "));
            put("text-decoration-style", style.to_owned());
            put("text-decoration-color", color.to_owned());
        }
        "transition" | "animation" => {
            let mut parts: [Vec<String>; 4] = Default::default();
            for one in split(value, b',') {
                let mut said = if name == "transition" {
                    ["all", "0s", "ease", "0s"]
                } else {
                    ["none", "0s", "ease", "0s"]
                }
                .map(str::to_owned);
                let mut times = 0;
                for word in split(one, b' ') {
                    if word.is_empty() {
                        continue;
                    }
                    if dimension(word).is_some_and(|(_, unit)| matches!(unit, "s" | "ms")) {
                        said[if times == 0 { 1 } else { 3 }] = word.to_owned();
                        times += 1;
                    } else if word.starts_with("ease")
                        || word.starts_with("linear")
                        || word.starts_with("cubic-bezier(")
                        || word.starts_with("step")
                    {
                        said[2] = word.to_owned();
                    } else if wide {
                        said = [word; 4].map(str::to_owned);
                    } else if number(word).is_none()
                        && !matches!(
                            word,
                            "infinite"
                                | "both"
                                | "forwards"
                                | "backwards"
                                | "alternate"
                                | "reverse"
                                | "running"
                                | "paused"
                                | "alternate-reverse"
                        )
                    {
                        said[0] = word.to_owned();
                    }
                }
                for (part, said) in parts.iter_mut().zip(said) {
                    part.push(said);
                }
            }
            let first = if name == "transition" {
                "property"
            } else {
                "name"
            };
            for (part, said) in [first, "duration", "timing-function", "delay"]
                .iter()
                .zip(parts)
            {
                put(&format!("{name}-{part}"), said.join(", "));
            }
        }
        "font" => font(&words, wide, put),
        _ => put(name, value.to_owned()),
    }
}

fn is_line(word: &str) -> bool {
    matches!(
        word,
        "none"
            | "hidden"
            | "dotted"
            | "dashed"
            | "solid"
            | "double"
            | "groove"
            | "ridge"
            | "inset"
            | "outset"
    )
}

fn color_word(word: &str) -> bool {
    word.eq_ignore_ascii_case("currentcolor") || color(word).is_some()
}

fn background(value: &str, wide: bool, put: &mut dyn FnMut(&str, String)) {
    let mut parts = [
        ("background-color", "transparent".to_owned()),
        ("background-image", "none".to_owned()),
        ("background-repeat", "repeat".to_owned()),
        ("background-attachment", "scroll".to_owned()),
        ("background-size", "auto".to_owned()),
        ("background-origin", "padding-box".to_owned()),
        ("background-clip", "border-box".to_owned()),
    ];
    if wide {
        for (name, _) in parts {
            put(name, value.to_owned());
        }
        return expand("background-position", value, put);
    }
    // The first layer says the image, and the last the color.
    let mut place = Vec::new();
    let mut images = Vec::new();
    for layer in split(value, b',') {
        let mut size = Vec::new();
        let mut sizing = false;
        let mut boxes = 0;
        // An address has slashes of its own.
        let words = split(layer, b' ').flat_map(|word| {
            let (first, rest) = match word.split_once('/') {
                Some((first, rest)) if !word.contains('(') => (first, Some(rest)),
                _ => (word, None),
            };
            [Some(first), rest.map(|_| "/"), rest].into_iter().flatten()
        });
        for word in words {
            match word {
                "" => {}
                "/" => sizing = true,
                "none" => {}
                "scroll" | "fixed" | "local" => parts[3].1 = word.to_owned(),
                _ if word.contains("repeat") || matches!(word, "space" | "round") => {
                    parts[2].1 = word.to_owned();
                }
                "border-box" | "padding-box" | "content-box" => {
                    if boxes == 0 {
                        parts[5].1 = word.to_owned();
                    }
                    parts[6].1 = word.to_owned();
                    boxes += 1;
                }
                _ if color_word(word) => parts[0].1 = word.to_owned(),
                _ if word.starts_with("url(")
                    || word.contains("gradient(")
                    || word.starts_with("image-set(") =>
                {
                    images.push(word);
                }
                _ if word.starts_with("calc(")
                    || word.starts_with(|c: char| {
                        c.is_ascii_digit() || matches!(c, '.' | '-' | '+')
                    })
                    || matches!(
                        word,
                        "left"
                            | "right"
                            | "top"
                            | "bottom"
                            | "center"
                            | "cover"
                            | "contain"
                            | "auto"
                    ) =>
                {
                    if sizing {
                        size.push(word);
                    } else {
                        place.push(word);
                    }
                }
                _ if word.contains('(') => parts[0].1 = word.to_owned(),
                // One word that means nothing here spoils the whole.
                _ => return,
            }
        }
        if !size.is_empty() {
            parts[4].1 = size.join(" ");
        }
    }
    if !images.is_empty() {
        parts[1].1 = images.join(", ");
    }
    for (name, said) in parts {
        put(name, said);
    }
    let place = if place.is_empty() {
        "0% 0%".to_owned()
    } else {
        place.join(" ")
    };
    expand("background-position", &place, put);
}

fn font(words: &[&str], wide: bool, put: &mut dyn FnMut(&str, String)) {
    let names = [
        "font-style",
        "font-weight",
        "font-variant",
        "font-size",
        "line-height",
        "font-family",
    ];
    if wide {
        for name in names {
            put(name, words[0].to_owned());
        }
        return;
    }
    let mut said = ["normal"; 5].map(str::to_owned);
    let mut at = 0;
    while let Some(word) = words.get(at) {
        at += 1;
        match *word {
            "normal" => {}
            "italic" | "oblique" => said[0] = (*word).to_owned(),
            "small-caps" => said[2] = (*word).to_owned(),
            "bold" | "bolder" | "lighter" => said[1] = (*word).to_owned(),
            _ if number(word).is_some() => said[1] = (*word).to_owned(),
            _ => {
                let (size, height) = word.split_once('/').unwrap_or((word, ""));
                said[3] = size.to_owned();
                let mut height = height.to_owned();
                if height.is_empty() && (word.ends_with('/') || words.get(at) == Some(&"/")) {
                    at += usize::from(!word.ends_with('/'));
                    height = words.get(at).copied().unwrap_or_default().to_owned();
                    at += 1;
                }
                if !height.is_empty() {
                    said[4] = height;
                }
                break;
            }
        }
    }
    let family = words.get(at..).unwrap_or_default().join(" ");
    // Without a family it is no font, or one of the system's.
    if family.is_empty() {
        return;
    }
    for (name, value) in names.into_iter().zip(said.into_iter().chain([family])) {
        put(name, value);
    }
}

fn takes_length(name: &str) -> bool {
    name.starts_with("margin")
        || name.starts_with("padding")
        || name.starts_with("border")
        || name.ends_with("width")
        || name.ends_with("height")
        || name.ends_with("gap")
        || matches!(
            name,
            "top"
                | "right"
                | "bottom"
                | "left"
                | "text-indent"
                | "letter-spacing"
                | "word-spacing"
                | "outline-offset"
                | "flex-basis"
                | "perspective"
        )
}

/// The properties [`own_style`] speaks of.
#[rustfmt::skip]
const OWN: &[&str] = &[
    "box-sizing",
    "color",
    "cursor",
    "display",
    "font-family",
    "font-size",
    "font-style",
    "font-weight",
    "margin-bottom",
    "margin-left",
    "margin-right",
    "margin-top",
    "overflow-x",
    "overflow-y",
    "padding-bottom",
    "padding-left",
    "padding-right",
    "padding-top",
    "position",
    "text-align",
    "text-decoration-line",
    "vertical-align",
    "white-space",
];

/// What a browser's own stylesheet gives an element.
fn own_style(document: &Document, key: NodeKey, name: &str) -> Option<&'static str> {
    if !OWN.contains(&name) {
        return None;
    }
    if !document
        .namespace(key)
        .is_some_and(|ns| &**ns == crate::HTML_NAMESPACE)
    {
        return None;
    }
    let tag: &str = document.local_name(key)?;
    let heading = || matches!(tag, "h1" | "h2" | "h3" | "h4" | "h5" | "h6");
    let list = || matches!(tag, "ul" | "ol" | "menu" | "dir");
    let cell = || matches!(tag, "td" | "th");
    let field = || matches!(tag, "input" | "textarea" | "select" | "button");
    let link = || tag == "a" && document.has_attribute(key, "href");
    match name {
        "display" => {
            if crate::style::undisplayed(document, key) {
                return Some("none");
            }
            Some(match tag {
                "address" | "article" | "aside" | "blockquote" | "body" | "center" | "dd"
                | "details" | "dialog" | "dir" | "div" | "dl" | "dt" | "fieldset"
                | "figcaption" | "figure" | "footer" | "form" | "h1" | "h2" | "h3" | "h4"
                | "h5" | "h6" | "header" | "hgroup" | "hr" | "html" | "legend" | "listing"
                | "main" | "menu" | "nav" | "ol" | "optgroup" | "option" | "p" | "plaintext"
                | "pre" | "search" | "section" | "ul" | "xmp" | "frameset" | "frame" => "block",
                "summary" => {
                    let first = document.parent(key).is_some_and(|parent| {
                        document.is_html_element(parent, "details")
                            && document
                                .children(parent)
                                .find(|child| document.is_html_element(*child, "summary"))
                                == Some(key)
                    });
                    if first { "list-item" } else { "block" }
                }
                "li" => "list-item",
                "area" | "base" | "basefont" | "datalist" | "head" | "link" | "meta"
                | "noembed" | "noframes" | "noscript" | "param" | "rp" | "script" | "style"
                | "template" | "title" => "none",
                "input"
                    if document
                        .attribute(key, "type")
                        .is_some_and(|kind| kind.eq_ignore_ascii_case("hidden")) =>
                {
                    "none"
                }
                "audio" if !document.has_attribute(key, "controls") => "none",
                "input" | "button" | "select" | "textarea" | "meter" | "progress" | "marquee" => {
                    "inline-block"
                }
                "table" => "table",
                "caption" => "table-caption",
                "colgroup" => "table-column-group",
                "col" => "table-column",
                "thead" => "table-header-group",
                "tbody" => "table-row-group",
                "tfoot" => "table-footer-group",
                "tr" => "table-row",
                "td" | "th" => "table-cell",
                "ruby" => "ruby",
                "rt" => "ruby-text",
                "slot" => "contents",
                _ => return None,
            })
        }
        "font-weight" => (heading() || matches!(tag, "b" | "strong" | "th")).then_some("700"),
        "font-style" => {
            matches!(tag, "i" | "em" | "cite" | "var" | "dfn" | "address").then_some("italic")
        }
        "font-size" => Some(match tag {
            "h1" => "2em",
            "h2" => "1.5em",
            "h3" => "1.17em",
            "h5" => "0.83em",
            "h6" => "0.67em",
            "small" | "sub" | "sup" => "smaller",
            "big" => "larger",
            "code" | "kbd" | "samp" | "pre" | "tt" | "listing" | "xmp" => "0.8125em",
            _ if field() => "13.3333px",
            _ => return None,
        }),
        "font-family" => matches!(
            tag,
            "code" | "kbd" | "samp" | "pre" | "tt" | "listing" | "xmp" | "textarea"
        )
        .then_some("monospace"),
        "margin-top" | "margin-bottom" => Some(match tag {
            "body" => "8px",
            "h1" => "0.67em",
            "h2" => "0.83em",
            "h4" => "1.33em",
            "h5" => "1.67em",
            "h6" => "2.33em",
            "h3" | "p" | "blockquote" | "figure" | "dl" | "pre" => "1em",
            "hr" => "0.5em",
            _ if list() => "1em",
            _ => return None,
        }),
        "margin-left" | "margin-right" => Some(match tag {
            "body" => "8px",
            "blockquote" | "figure" => "40px",
            "dd" if name == "margin-left" => "40px",
            "hr" => "auto",
            _ => return None,
        }),
        "padding-left" if list() => Some("40px"),
        "padding-top" | "padding-right" | "padding-bottom" | "padding-left" if cell() => {
            Some("1px")
        }
        "color" if link() => Some("rgb(0, 0, 238)"),
        "text-decoration-line" => match tag {
            "u" | "ins" => Some("underline"),
            "s" | "strike" | "del" => Some("line-through"),
            _ => link().then_some("underline"),
        },
        "cursor" => {
            if link() {
                Some("pointer")
            } else {
                match tag {
                    "textarea" | "input" => Some("text"),
                    "button" | "select" | "label" => Some("default"),
                    _ => None,
                }
            }
        }
        "white-space" => match tag {
            "pre" | "listing" | "xmp" | "plaintext" => Some("pre"),
            "textarea" => Some("pre-wrap"),
            _ => None,
        },
        "text-align" => match tag {
            "th" | "caption" | "center" | "button" => Some("center"),
            _ => None,
        },
        "list-style-type" if tag == "ol" => Some("decimal"),
        "vertical-align" => match tag {
            "sub" => Some("sub"),
            "sup" => Some("super"),
            "td" | "th" | "tr" | "thead" | "tbody" | "tfoot" => Some("middle"),
            _ => None,
        },
        "box-sizing" => matches!(tag, "table" | "button" | "select").then_some("border-box"),
        "position" if tag == "dialog" => Some(if document.is_marked(key, crate::Mark::Modal) {
            "fixed"
        } else {
            "absolute"
        }),
        "position" if document.has_attribute(key, "popover") => Some("fixed"),
        "overflow-x" | "overflow-y" => (tag == "textarea").then_some("auto"),
        _ => None,
    }
}

/// The initial value of a longhand, and whether it is inherited.
fn known(name: &str) -> Option<(&'static str, &'static str, bool)> {
    KNOWN
        .binary_search_by(|(known, ..)| (*known).cmp(name))
        .ok()
        .map(|at| KNOWN[at])
}

/// The longhands, with what each is when nothing says and whether it is
/// inherited. In the order of their names.
#[rustfmt::skip]
const KNOWN: &[(&str, &str, bool)] = &[
    ("accent-color", "auto", true),
    ("align-content", "normal", false),
    ("align-items", "normal", false),
    ("align-self", "auto", false),
    ("animation-delay", "0s", false),
    ("animation-direction", "normal", false),
    ("animation-duration", "0s", false),
    ("animation-fill-mode", "none", false),
    ("animation-iteration-count", "1", false),
    ("animation-name", "none", false),
    ("animation-play-state", "running", false),
    ("animation-timing-function", "ease", false),
    ("appearance", "none", false),
    ("aspect-ratio", "auto", false),
    ("backdrop-filter", "none", false),
    ("backface-visibility", "visible", false),
    ("background-attachment", "scroll", false),
    ("background-blend-mode", "normal", false),
    ("background-clip", "border-box", false),
    ("background-color", "rgba(0, 0, 0, 0)", false),
    ("background-image", "none", false),
    ("background-origin", "padding-box", false),
    ("background-position-x", "0%", false),
    ("background-position-y", "0%", false),
    ("background-repeat", "repeat", false),
    ("background-size", "auto", false),
    ("border-bottom-color", "currentcolor", false),
    ("border-bottom-left-radius", "0px", false),
    ("border-bottom-right-radius", "0px", false),
    ("border-bottom-style", "none", false),
    ("border-bottom-width", "3px", false),
    ("border-collapse", "separate", true),
    ("border-left-color", "currentcolor", false),
    ("border-left-style", "none", false),
    ("border-left-width", "3px", false),
    ("border-right-color", "currentcolor", false),
    ("border-right-style", "none", false),
    ("border-right-width", "3px", false),
    ("border-spacing", "0px 0px", true),
    ("border-top-color", "currentcolor", false),
    ("border-top-left-radius", "0px", false),
    ("border-top-right-radius", "0px", false),
    ("border-top-style", "none", false),
    ("border-top-width", "3px", false),
    ("bottom", "auto", false),
    ("box-shadow", "none", false),
    ("box-sizing", "content-box", false),
    ("break-after", "auto", false),
    ("break-before", "auto", false),
    ("break-inside", "auto", false),
    ("caption-side", "top", true),
    ("caret-color", "currentcolor", true),
    ("clear", "none", false),
    ("clip", "auto", false),
    ("clip-path", "none", false),
    ("color", "rgb(0, 0, 0)", true),
    ("color-scheme", "normal", true),
    ("column-count", "auto", false),
    ("column-gap", "normal", false),
    ("column-width", "auto", false),
    ("contain", "none", false),
    ("container-name", "none", false),
    ("container-type", "normal", false),
    ("content", "normal", false),
    ("content-visibility", "visible", false),
    ("counter-increment", "none", false),
    ("counter-reset", "none", false),
    ("cursor", "auto", true),
    ("direction", "ltr", true),
    ("display", "inline", false),
    ("empty-cells", "show", true),
    ("fill", "rgb(0, 0, 0)", true),
    ("fill-opacity", "1", true),
    ("filter", "none", false),
    ("flex-basis", "auto", false),
    ("flex-direction", "row", false),
    ("flex-grow", "0", false),
    ("flex-shrink", "1", false),
    ("flex-wrap", "nowrap", false),
    ("float", "none", false),
    ("font-family", "serif", true),
    ("font-feature-settings", "normal", true),
    ("font-kerning", "auto", true),
    ("font-size", "16px", true),
    ("font-stretch", "100%", true),
    ("font-style", "normal", true),
    ("font-variant", "normal", true),
    ("font-weight", "400", true),
    ("grid-area", "auto", false),
    ("grid-auto-columns", "auto", false),
    ("grid-auto-flow", "row", false),
    ("grid-auto-rows", "auto", false),
    ("grid-column", "auto", false),
    ("grid-row", "auto", false),
    ("grid-template-areas", "none", false),
    ("grid-template-columns", "none", false),
    ("grid-template-rows", "none", false),
    ("height", "auto", false),
    ("hyphens", "manual", true),
    ("image-rendering", "auto", true),
    ("isolation", "auto", false),
    ("justify-content", "normal", false),
    ("justify-items", "normal", false),
    ("justify-self", "auto", false),
    ("left", "auto", false),
    ("letter-spacing", "normal", true),
    ("line-height", "normal", true),
    ("list-style-image", "none", true),
    ("list-style-position", "outside", true),
    ("list-style-type", "disc", true),
    ("margin-bottom", "0px", false),
    ("margin-left", "0px", false),
    ("margin-right", "0px", false),
    ("margin-top", "0px", false),
    ("mask-image", "none", false),
    ("max-height", "none", false),
    ("max-width", "none", false),
    ("min-height", "0px", false),
    ("min-width", "0px", false),
    ("mix-blend-mode", "normal", false),
    ("object-fit", "fill", false),
    ("object-position", "50% 50%", false),
    ("opacity", "1", false),
    ("order", "0", false),
    ("orphans", "2", true),
    ("outline-color", "currentcolor", false),
    ("outline-offset", "0px", false),
    ("outline-style", "none", false),
    ("outline-width", "3px", false),
    ("overflow-anchor", "auto", false),
    ("overflow-wrap", "normal", true),
    ("overflow-x", "visible", false),
    ("overflow-y", "visible", false),
    ("overscroll-behavior", "auto", false),
    ("padding-bottom", "0px", false),
    ("padding-left", "0px", false),
    ("padding-right", "0px", false),
    ("padding-top", "0px", false),
    ("perspective", "none", false),
    ("pointer-events", "auto", true),
    ("position", "static", false),
    ("quotes", "auto", true),
    ("resize", "none", false),
    ("right", "auto", false),
    ("rotate", "none", false),
    ("row-gap", "normal", false),
    ("scale", "none", false),
    ("scroll-behavior", "auto", false),
    ("scroll-snap-type", "none", false),
    ("stroke", "none", true),
    ("stroke-opacity", "1", true),
    ("stroke-width", "1px", true),
    ("tab-size", "8", true),
    ("table-layout", "auto", false),
    ("text-align", "start", true),
    ("text-decoration-color", "currentcolor", false),
    ("text-decoration-line", "none", false),
    ("text-decoration-style", "solid", false),
    ("text-indent", "0px", true),
    ("text-overflow", "clip", false),
    ("text-rendering", "auto", true),
    ("text-shadow", "none", true),
    ("text-transform", "none", true),
    ("text-wrap", "wrap", true),
    ("top", "auto", false),
    ("touch-action", "auto", false),
    ("transform", "none", false),
    ("transform-origin", "50% 50%", false),
    ("transform-style", "flat", false),
    ("transition-delay", "0s", false),
    ("transition-duration", "0s", false),
    ("transition-property", "all", false),
    ("transition-timing-function", "ease", false),
    ("translate", "none", false),
    ("unicode-bidi", "normal", false),
    ("user-select", "auto", false),
    ("vertical-align", "baseline", false),
    ("visibility", "visible", true),
    ("white-space", "normal", true),
    ("widows", "2", true),
    ("width", "auto", false),
    ("will-change", "auto", false),
    ("word-break", "normal", true),
    ("word-spacing", "0px", true),
    ("writing-mode", "horizontal-tb", true),
    ("z-index", "auto", false),
    ("zoom", "1", false),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(html: &str, id: &str, names: &[&str]) -> Vec<String> {
        let document = crate::parse_html(html.as_bytes()).document;
        let sources = Sources {
            external: &|_, _| None,
            owned: &HashMap::default(),
            adopted: &[],
        };
        let mut read = Read::default();
        let root = document.document_node();
        let computed = Computed::of(&document, root, (1000, 500), &sources, &mut read, None);
        let setting = Setting {
            document: &document,
            address: &|url| format!("http://x/{url}"),
        };
        let key = document.element_by_id(id).unwrap();
        names
            .iter()
            .map(|name| {
                computed
                    .value(&setting, key, name)
                    .map_or("?".into(), |value| value.to_string())
            })
            .collect()
    }

    #[test]
    fn the_known_properties_are_in_order() {
        assert!(KNOWN.is_sorted_by(|a, b| a.0 < b.0));
    }

    #[test]
    fn the_cascade_decides() {
        let html = "<style>#a{color:red}.b{color:blue}p{color:green!important}.b{width:50%}</style>\
            <style>.b{margin:1em 2px}p{margin-top:9px}</style><p id=a class=b style='width:3em;color:pink'>";
        assert_eq!(
            ask(
                html,
                "a",
                &["color", "width", "margin", "margin-top", "display"]
            ),
            ["rgb(0, 128, 0)", "48px", "16px 2px", "16px", "block"]
        );
    }

    #[test]
    fn values_are_inherited_and_worked_out() {
        let html = "<style>:root{font-size:20px;--a:calc(1px + 2px);--b:var(--a)}\
            #o{font-size:1.5em;line-height:2;--a:9px;color:#abc;text-decoration:underline}\
            #i{font-size:50%;width:var(--b);height:var(--none, 2rem);border:solid var(--c,hsl(120 100% 50% / 50%));top:var(--none)}</style>\
            <div id=o><b id=i>x</b></div>";
        assert_eq!(
            ask(
                html,
                "i",
                &[
                    "font-size",
                    "line-height",
                    "width",
                    "height",
                    "--a",
                    "color",
                    "border-top-color",
                    "border-left-width",
                    "font-weight",
                    "text-decoration-line",
                    "top",
                    "nonsense"
                ]
            ),
            [
                "15px",
                "30px",
                "calc(1px + 2px)",
                "40px",
                "9px",
                "rgb(170, 187, 204)",
                "rgba(0, 255, 0, 0.5)",
                "3px",
                "700",
                "none",
                "auto",
                "?"
            ]
        );
    }

    #[test]
    fn a_font_size_may_be_a_sum() {
        for (size, wanted) in [
            ("calc(4px * 10)", "40px"),
            ("calc(1rem + 2vw)", "40px"),
            ("clamp(2rem, 1rem + 1vw, 5rem)", "40px"),
            ("max(10px, min(3em, 80%, 7px * (1 + 1)))", "14px"),
            ("calc(1em / 2 - -3px)", "13px"),
            // These come to nothing, and leave the size around them.
            ("calc(1px / 0)", "20px"),
            ("calc(2px", "20px"),
            ("calc(1cqw * 2)", "20px"),
            ("round(up, 3px, 2px)", "20px"),
        ] {
            let html = format!(
                "<style>:root{{font-size:20px}}#a{{font-size:{size}}}</style><p><b id=a>x</b></p>"
            );
            assert_eq!(ask(&html, "a", &["font-size"]), [wanted], "{size}");
        }
        // However deep they go.
        let html = format!(
            "<style>b{{font-size:calc(1em + 0px)}}#a{{font-size:{}1px{}}}</style>{}<i id=a>x",
            "calc(".repeat(5000),
            ")".repeat(5000),
            "<b>".repeat(400)
        );
        assert_eq!(ask(&html, "a", &["font-size"]), ["16px"]);
    }

    #[test]
    fn variables_that_go_round_come_to_nothing() {
        let html = "<style>#a{--a:var(--b);--b:var(--a);width:var(--a);height:var(--a, 1px)}</style><p id=a>";
        assert_eq!(
            ask(html, "a", &["width", "height", "--a"]),
            ["auto", "1px", "?"]
        );
    }

    #[test]
    fn shorthands_are_taken_apart_and_put_together() {
        let html = "<style>#a{background:url(i.png) no-repeat center/cover #fff;flex:2;font:italic bold 12px/1.5 'Open Sans',serif;\
            transition:opacity 200ms,top 1s ease-in 50ms;overflow:hidden auto;inset:0;border:0}</style><p id=a>";
        assert_eq!(
            ask(
                html,
                "a",
                &[
                    "background-image",
                    "background-color",
                    "background-size",
                    "background-position",
                    "flex",
                    "font",
                    "transition-duration",
                    "transition-delay",
                    "overflow",
                    "left",
                    "border-top-style"
                ]
            ),
            [
                "url(\"http://x/i.png\")",
                "rgb(255, 255, 255)",
                "cover",
                "50% 50%",
                "2 1 0%",
                "italic 700 12px / 18px \"Open Sans\", serif",
                "0.2s, 1s",
                "0s, 0.05s",
                "hidden auto",
                "0px",
                "none"
            ]
        );
    }

    #[test]
    fn boxes_that_leave_the_line_are_blocks() {
        let html = "<div style='display:flex'><span id=a></span></div><i id=b style='position:absolute'></i>\
            <i id=c></i><dialog id=d></dialog><div id=e hidden style='display:grid'></div>";
        for (id, display) in [
            ("a", "block"),
            ("b", "block"),
            ("c", "inline"),
            ("d", "none"),
            ("e", "grid"),
        ] {
            assert_eq!(ask(html, id, &["display"]), [display], "{id}");
        }
    }

    #[test]
    fn a_change_is_seen_however_small() {
        let html = "<style>#a{color:red;--w:1px}[data-x=on] b,[style*=late] i{color:blue}b{width:var(--w)}</style>\
            <p id=a><b id=b></b><i id=i></i></p>";
        let mut document = crate::parse_html(html.as_bytes()).document;
        let sources = Sources {
            external: &|_, _| None,
            owned: &HashMap::default(),
            adopted: &[],
        };
        let root = document.document_node();
        let computed = Computed::of(
            &document,
            root,
            (9, 9),
            &sources,
            &mut Read::default(),
            None,
        );
        let [a, b, i] = ["a", "b", "i"].map(|id| document.element_by_id(id).unwrap());
        let ask = |document: &Document, key, name| {
            let setting = Setting {
                document,
                address: &|url| url.to_owned(),
            };
            computed.value(&setting, key, name).unwrap().to_string()
        };
        assert_eq!(ask(&document, b, "color"), "rgb(255, 0, 0)");
        document.set_attribute_html(a, "data-x", "on");
        assert_eq!(ask(&document, b, "color"), "rgb(0, 0, 255)");
        document.set_attribute_html(a, "data-x", "off");
        document.set_attribute_html(a, "style", "color: lime; --w: 2px");
        assert_eq!(ask(&document, b, "color"), "rgb(0, 255, 0)");
        assert_eq!(ask(&document, b, "width"), "2px");
        assert_eq!(ask(&document, i, "color"), "rgb(0, 255, 0)");
        document.set_attribute_html(a, "style", "margin: 0 /* late */");
        assert_eq!(ask(&document, b, "width"), "1px");
        assert_eq!(ask(&document, i, "color"), "rgb(0, 0, 255)");
        for turn in 0..100 {
            document.set_attribute_html(b, "aria-x", &turn.to_string());
        }
        document.set_attribute_html(b, "id", "a");
        document.set_attribute_html(b, "aria-x", "last");
        assert_eq!(ask(&document, b, "color"), "rgb(255, 0, 0)");
    }
}
