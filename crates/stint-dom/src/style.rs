//! The `display` and `visibility` a document's stylesheets and inline styles
//! give its elements, as far as the text of a page needs them.
//!
//! This is not a layout engine. What it cannot read, such as an unknown
//! media feature or a selector the engine does not support, does not apply,
//! so text is shown unless a rule clearly hides it. What is not in the
//! document itself, as an external stylesheet or a rule a script added, the
//! caller provides through [`Sources`].

use std::borrow::Cow;
use std::sync::Arc;

use rustc_hash::FxHashMap as HashMap;

use crate::computed::{Declared, declare};
use crate::query::{RuleKey, SelectorList};
use crate::{Document, Mark, NodeKey, Step};

/// How deep blocks may nest, and how long a selector may grow by nesting.
/// What goes past either is skipped.
const MAX_DEPTH: usize = 16;
const MAX_SELECTOR: usize = 4096;
/// How many imports one document's stylesheets may come to.
const MAX_IMPORTS: usize = 256;

/// What a declaration wins by, most telling first: importance, being inline,
/// the rank of its cascade layer, specificity, and source order.
pub(crate) type Priority = (bool, bool, u32, u32, u32);

/// What a `display` says, as far as the text of an element goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Display {
    None,
    /// On lines of its own, as `block` is.
    Block,
    /// On lines of its own, and so is each thing in it: `flex` and `grid`.
    Arranged,
    /// In a line, with the things in it beside each other: `inline-flex`.
    InlineArranged,
    /// As if what is in it were in its parent.
    Contents,
    /// In a line, or whatever the element is without a style.
    Other,
}

impl Display {
    /// What a value a browser takes says.
    fn of(value: &str) -> Self {
        let has = |word: &str| value.split_ascii_whitespace().any(|part| part == word);
        let arranged = ["flex", "grid", "-webkit-flex"].into_iter().any(has);
        match value {
            "none" => Self::None,
            "contents" => Self::Contents,
            "inline-flex" | "inline-grid" | "-webkit-inline-flex" => Self::InlineArranged,
            _ if arranged && has("inline") => Self::InlineArranged,
            _ if arranged => Self::Arranged,
            "block" | "flow-root" | "list-item" | "table" | "table-row" | "table-caption"
            | "table-row-group" | "table-header-group" | "table-footer-group" | "-webkit-box" => {
                Self::Block
            }
            _ if has("block") => Self::Block,
            _ => Self::Other,
        }
    }
}

/// How the text of an element stands to what is before and after it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Flow {
    /// It runs on.
    #[default]
    Inline,
    /// There is a space between.
    Spaced,
    /// It is on lines of its own.
    Lined,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Property {
    Display(Display),
    /// `visibility`, and whether it shows the element. `None` inherits.
    Visibility(Option<bool>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Declaration {
    property: Property,
    important: bool,
}

/// The declarations that won for one element, and what they won by.
#[derive(Clone, Copy, Default)]
struct Winners {
    display: Option<(Priority, Display)>,
    visibility: Option<(Priority, Option<bool>)>,
}

impl Winners {
    fn apply(&mut self, declaration: Declaration, priority: Priority) {
        fn put<T>(slot: &mut Option<(Priority, T)>, priority: Priority, value: T) {
            if slot
                .as_ref()
                .is_none_or(|(current, _)| priority >= *current)
            {
                *slot = Some((priority, value));
            }
        }
        match declaration.property {
            Property::Display(display) => put(&mut self.display, priority, display),
            Property::Visibility(shows) => put(&mut self.visibility, priority, shows),
        }
    }
}

/// What an element's styles say of its text.
pub(crate) struct Shown {
    /// Neither the element nor anything in it is shown.
    pub removed: bool,
    /// Whether its text is visible. `None` is as its parent's is.
    pub visible: Option<bool>,
    /// The `display` the page gives it, if it gives any.
    display: Option<Display>,
}

impl Shown {
    /// How the element stands to what is around it, in a parent that has
    /// what is in it stand as `around` says.
    pub fn flow(&self, around: Flow) -> Flow {
        match self.display {
            Some(Display::Block | Display::Arranged) => Flow::Lined,
            Some(Display::Contents) => Flow::Inline,
            _ => around,
        }
    }

    /// How what is in the element stands to each other.
    pub fn inside(&self, around: Flow) -> Flow {
        match self.display {
            Some(Display::Arranged) => Flow::Lined,
            Some(Display::InlineArranged) => Flow::Spaced,
            Some(Display::Contents) => around,
            _ => Flow::Inline,
        }
    }
}

/// Finds an external stylesheet by the address in a `link` or an `@import`:
/// one in the document itself, or one in the stylesheet at the address given
/// first. Returns the whole address and the CSS, when it is to be had.
pub type External<'a> = &'a dyn Fn(Option<&str>, &str) -> Option<(String, Arc<str>)>;

/// The styles of a document that are not in it.
pub struct Sources<'a> {
    pub external: External<'a>,
    /// What `style` elements hold instead of their text, where scripts have
    /// changed their rules.
    pub owned: &'a HashMap<NodeKey, String>,
    /// The document's `adoptedStyleSheets`, in order.
    pub adopted: &'a [String],
}

/// What a document's stylesheets say of its elements. The default has read
/// none of them, and goes by inline styles alone.
#[derive(Default)]
pub struct Styles {
    sheets: HashMap<NodeKey, Winners>,
}

impl Styles {
    /// Read the `style` elements of a document, for a viewport of this size.
    pub fn in_document(document: &Document, viewport: (u32, u32)) -> Self {
        let sources = Sources {
            external: &|_, _| None,
            owned: &HashMap::default(),
            adopted: &[],
        };
        Self::of(document, viewport, &sources)
    }

    /// Read all of a document's stylesheets, for a viewport of this size.
    pub fn of(document: &Document, viewport: (u32, u32), sources: &Sources<'_>) -> Self {
        let sheet = Sheet::of(document, viewport, sources);
        let mut styles = Self::default();
        if sheet.rules.is_empty() {
            return styles;
        }
        let index = Index::of(sheet.rules);
        elements(document, |key, name| {
            let mut winners = Winners::default();
            index.each(document, key, name, &Around::ANY, |rule| {
                for declaration in &rule.declarations {
                    winners.apply(*declaration, rule.rank(declaration.important));
                }
            });
            if winners.display.is_some() || winners.visibility.is_some() {
                styles.sheets.insert(key, winners);
            }
        });
        styles
    }

    /// Ask `sources` for every external stylesheet that applies, and for
    /// what those import, without matching any rule.
    pub fn look_up(document: &Document, viewport: (u32, u32), sources: &Sources<'_>) {
        Sheet::of(document, viewport, sources);
    }

    /// The same styles for a copy of the document, given which node of the
    /// copy each node became.
    pub fn moved(&self, keys: &HashMap<NodeKey, NodeKey>) -> Self {
        let mut styles = Self::default();
        styles.adopt(self, keys);
        styles
    }

    /// Add the styles of nodes copied in from another document.
    pub fn adopt(&mut self, from: &Self, keys: &HashMap<NodeKey, NodeKey>) {
        self.sheets.extend(
            from.sheets
                .iter()
                .filter_map(|(key, winners)| Some((*keys.get(key)?, *winners))),
        );
    }

    /// Hide what is put inside `element`: all of it, or only what does not
    /// say it is visible.
    pub fn hide(&mut self, element: NodeKey, removed: bool) {
        let first = (true, true, u32::MAX, u32::MAX, u32::MAX);
        let winners = self.sheets.entry(element).or_default();
        if removed {
            winners.display = Some((first, Display::None));
        } else {
            winners.visibility = Some((first, Some(false)));
        }
    }

    /// Whether a node is displayed, and whether its text is visible, by its
    /// own styles and those of what it is in.
    pub fn state(&self, document: &Document, node: NodeKey) -> (bool, bool) {
        let mut visible = None;
        for key in std::iter::successors(Some(node), |key| document.parent(*key)) {
            if document.is_element(key) {
                let shown = self.shown(document, key);
                if shown.removed {
                    return (false, false);
                }
                visible = visible.or(shown.visible);
            }
        }
        (true, visible.unwrap_or(true))
    }

    /// What the element's styles come to, its inline style included.
    pub(crate) fn shown(&self, document: &Document, key: NodeKey) -> Shown {
        let mut winners = self.sheets.get(&key).copied().unwrap_or_default();
        if let Some(style) = document.attribute(key, "style") {
            for part in split(style, b';') {
                if let Some(declaration) = declaration(part) {
                    let priority = (declaration.important, true, 0, 0, 0);
                    winners.apply(declaration, priority);
                }
            }
        }
        let display = winners.display.map(|(_, display)| display);
        Shown {
            removed: folded(document, key)
                || display.map_or_else(
                    || undisplayed(document, key),
                    |display| display == Display::None,
                ),
            visible: winners.visibility.and_then(|(_, shows)| shows),
            display,
        }
    }
}

/// Whether the browser's own styles leave an element out: one that is
/// `hidden`, a dialog or a popover that is not open. Any `display` of the
/// page's overrides these.
pub(crate) fn undisplayed(document: &Document, key: NodeKey) -> bool {
    document.has_attribute(key, "hidden")
        || document.has_attribute(key, "popover") && !document.is_marked(key, Mark::Popover)
        || document.is_html_element(key, "dialog") && !document.has_attribute(key, "open")
}

/// Whether an element is in a `details` that is closed, which shows its
/// first `summary` alone.
pub(crate) fn folded(document: &Document, key: NodeKey) -> bool {
    document.parent(key).is_some_and(|parent| {
        document.is_html_element(parent, "details")
            && !document.has_attribute(parent, "open")
            && document
                .children(parent)
                .find(|child| document.is_html_element(*child, "summary"))
                != Some(key)
    })
}

/// The elements whose text a visitor does not see, and those that a style
/// sets apart from what is around them, by their place among the document's
/// elements in tree order, which is that of `querySelectorAll('*')`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hidden {
    /// Not displayed, and nothing inside them is.
    pub removed: Vec<usize>,
    /// Displayed, with their own text invisible. An element inside one that
    /// is visible again is not listed.
    pub invisible: Vec<usize>,
    /// On lines of their own, as the items of a flex container are. One
    /// whose tag alone says so is not listed.
    pub lined: Vec<usize>,
    /// With a space around them, as the items of an inline container are.
    pub spaced: Vec<usize>,
}

/// The elements of the document that these styles hide or set apart.
pub fn hidden_elements(document: &Document, styles: &Styles) -> Hidden {
    let mut hidden = Hidden::default();
    let mut open = vec![(true, Flow::Inline)];
    let mut place = 0;
    document.visit(document.document_node(), |step| {
        match step {
            Step::Enter(key) if document.is_element(key) => {
                let shown = styles.shown(document, key);
                let (inherited, around) = open.last().copied().unwrap_or_default();
                let sees = shown.visible.unwrap_or(inherited);
                if shown.removed {
                    hidden.removed.push(place);
                } else {
                    if !sees {
                        hidden.invisible.push(place);
                    }
                    match shown.flow(around) {
                        Flow::Inline => {}
                        _ if crate::text::is_block(document, key) => {}
                        Flow::Lined => hidden.lined.push(place),
                        Flow::Spaced => hidden.spaced.push(place),
                    }
                }
                open.push((sees, shown.inside(around)));
                place += 1;
            }
            Step::Leave(key) if document.is_element(key) => {
                open.pop();
            }
            _ => {}
        }
        true
    });
    hidden
}

/// Call `at` with each element and its name, in tree order.
fn elements(document: &Document, at: impl FnMut(NodeKey, &str)) {
    elements_in(document, document.document_node(), at);
}

fn elements_in(document: &Document, root: NodeKey, mut at: impl FnMut(NodeKey, &str)) {
    document.visit(root, |step| {
        if let Step::Enter(key) = step
            && let Some(name) = document.local_name(key)
        {
            at(key, name);
        }
        true
    });
}

pub(crate) struct Rule {
    selector: SelectorList,
    /// What has to be around an element for the rule to match.
    around: Around,
    specificity: u32,
    order: u32,
    /// Which cascade layer the rule is in, by when it was first named.
    layer: Option<u32>,
    declarations: Vec<Declaration>,
    /// Every declaration, where the sheet was read for them.
    pub all: Arc<[Declared]>,
}

impl Rule {
    /// What a declaration of the rule wins by.
    pub fn rank(&self, important: bool) -> Priority {
        let layer = match (self.layer, important) {
            (None, false) => u32::MAX,
            (None, true) => 0,
            (Some(layer), false) => layer,
            // Importance turns the order of the layers around.
            (Some(layer), true) => u32::MAX - layer,
        };
        (important, false, layer, self.specificity, self.order)
    }
}

/// The rules of one document that set `display` or `visibility`.
struct Sheet<'a> {
    rules: Vec<Rule>,
    order: u32,
    layers: Vec<String>,
    viewport: (u32, u32),
    external: External<'a>,
    /// The stylesheets being imported now, so that none imports itself.
    open: Vec<String>,
    imports: usize,
    /// Whether to keep every declaration, and not only what hides.
    whole: bool,
}

impl<'a> Sheet<'a> {
    fn new(viewport: (u32, u32), external: External<'a>) -> Self {
        Self {
            rules: Vec::new(),
            order: 0,
            layers: Vec::new(),
            viewport,
            external,
            open: Vec::new(),
            imports: 0,
            whole: false,
        }
    }

    fn of(document: &Document, viewport: (u32, u32), sources: &Sources<'a>) -> Self {
        let mut sheet = Self::new(viewport, sources.external);
        sheet.add(document, document.document_node(), sources);
        sheet
    }

    fn add(&mut self, document: &Document, root: NodeKey, sources: &Sources<'_>) {
        let viewport = self.viewport;
        each_sheet(document, root, viewport, |key, name| {
            if name == "style" {
                match sources.owned.get(&key) {
                    Some(css) => self.whole(css, None),
                    None => self.whole(&document.text_content(key), None),
                }
            } else if let Some(href) = document.attribute(key, "href") {
                self.import(None, href.trim(), None);
            }
        });
        for css in sources.adopted {
            self.whole(css, None);
        }
    }

    fn whole(&mut self, css: &str, layer: Option<u32>) {
        self.read(&strip_comments(css), None, layer, true, 0);
    }

    fn import(&mut self, from: Option<&str>, reference: &str, layer: Option<u32>) {
        if reference.is_empty() || self.imports >= MAX_IMPORTS || self.open.len() > MAX_DEPTH {
            return;
        }
        if let Some((url, css)) = (self.external)(from, reference)
            && !self.open.contains(&url)
        {
            self.imports += 1;
            self.open.push(url);
            self.whole(&css, layer);
            self.open.pop();
        }
    }

    /// Follow an `@import`, given what comes after the word.
    fn import_rule(&mut self, rule: &str, layer: Option<u32>) {
        let rule = rule.trim();
        let (reference, rest) = if let Some(rest) = strip_word(rule, "url(") {
            let end = find(rest, 0, |byte| byte == b')');
            (&rest[..end], rest.get(end + 1..).unwrap_or_default())
        } else {
            let Some(quote) = rule.chars().next().filter(|c| matches!(c, '"' | '\'')) else {
                return;
            };
            let Some(end) = rule[1..].find(quote) else {
                return;
            };
            rule.split_at(end + 2)
        };
        let reference = reference.trim().trim_matches(['"', '\'']).to_owned();
        let mut rest = rest.trim();
        let mut layer = layer;
        if let Some(named) = strip_word(rest, "layer(") {
            let end = find(named, 0, |byte| byte == b')');
            layer = Some(self.layer(named[..end].trim()));
            rest = named.get(end + 1..).unwrap_or_default().trim();
        } else if let Some(after) = strip_word(rest, "layer")
            .filter(|after| after.is_empty() || after.starts_with([' ', '\t', '\n', '\r']))
        {
            layer = Some(self.layer(""));
            rest = after.trim();
        }
        if let Some(condition) = strip_word(rest, "supports(") {
            let end = find(condition, 0, |byte| byte == b')');
            if !supported(&condition[..end]) {
                return;
            }
            rest = condition.get(end + 1..).unwrap_or_default().trim();
        }
        if media_matches(rest, self.viewport) {
            let from = self.open.last().cloned();
            self.import(from.as_deref(), &reference, layer);
        }
    }

    fn layer(&mut self, name: &str) -> u32 {
        let at = self.layers.iter().position(|known| known == name);
        // Each layer without a name is one of its own.
        at.filter(|_| !name.is_empty()).unwrap_or_else(|| {
            self.layers.push(name.to_owned());
            self.layers.len() - 1
        }) as u32
    }

    /// Read a stylesheet, or the block of a rule whose selector is `parent`.
    fn read(
        &mut self,
        css: &str,
        parent: Option<&str>,
        layer: Option<u32>,
        // Whether imports may still come: only before any other rule.
        mut importing: bool,
        depth: usize,
    ) {
        if depth > MAX_DEPTH {
            return;
        }
        // A rule's own declarations come before those of rules inside it.
        self.order += 1;
        let order = self.order;
        let mut declarations = Vec::new();
        let mut all = Vec::new();
        let mut at = 0;
        while at < css.len() {
            let end = find(css, at, |byte| matches!(byte, b'{' | b';' | b'}'));
            let head = css[at..end].trim();
            if css.as_bytes().get(end) != Some(&b'{') {
                at = end + 1;
                if let Some(names) = head.strip_prefix("@layer") {
                    for name in names.split(',') {
                        self.layer(name.trim());
                    }
                } else if let Some(rule) = strip_word(head, "@import") {
                    if importing {
                        self.import_rule(rule, layer);
                    }
                } else if parent.is_some() {
                    declarations.extend(declaration(head));
                    if self.whole {
                        declare(head, &mut all);
                    }
                }
                continue;
            }
            importing = false;
            let close = closing(css, end);
            let body = &css[end + 1..close];
            at = close + 1;
            let Some(rule) = head.strip_prefix('@') else {
                if let Some(selector) = nested(head, parent) {
                    self.read(body, Some(&selector), layer, false, depth + 1);
                }
                continue;
            };
            let name = rule
                .split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
                .next()
                .unwrap_or_default();
            let condition = rule[name.len()..].trim();
            let layer = match name.to_ascii_lowercase().as_str() {
                "media" if media_matches(condition, self.viewport) => layer,
                "supports" if supported(condition) => layer,
                "layer" => Some(self.layer(condition)),
                _ => continue,
            };
            self.read(body, parent, layer, false, depth + 1);
        }
        let Some(parent) = parent.filter(|_| !declarations.is_empty() || !all.is_empty()) else {
            return;
        };
        let all: Arc<[Declared]> = all.into();
        for selector in split(parent, b',') {
            if let Ok(selector) = SelectorList::parse(selector) {
                self.rules.push(Rule {
                    specificity: selector.specificity(),
                    around: if self.whole {
                        Around::of(selector.around().iter())
                    } else {
                        Around::default()
                    },
                    selector,
                    order,
                    layer,
                    declarations: declarations.clone(),
                    all: all.clone(),
                });
            }
        }
    }
}

/// A rule's selector with that of the rule around it written out.
fn nested(selector: &str, parent: Option<&str>) -> Option<String> {
    let Some(parent) = parent else {
        return Some(selector.to_owned());
    };
    let parent = format!(":is({parent})");
    let mut whole = String::new();
    for part in split(selector, b',') {
        if !whole.is_empty() {
            whole.push(',');
        }
        if part.contains('&') {
            whole.push_str(&part.replace('&', &parent));
        } else {
            whole.push_str(&parent);
            whole.push(' ');
            whole.push_str(part);
        }
        if whole.len() > MAX_SELECTOR {
            return None;
        }
    }
    Some(whole)
}

/// Call `at` with each `style` and stylesheet `link` below `root` that
/// applies, and its name.
fn each_sheet(
    document: &Document,
    root: NodeKey,
    viewport: (u32, u32),
    mut at: impl FnMut(NodeKey, &str),
) {
    elements_in(document, root, |key, name| {
        if !matches!(name, "style" | "link")
            || document
                .attribute(key, "type")
                .is_some_and(|kind| !kind.is_empty() && !kind.eq_ignore_ascii_case("text/css"))
            || document
                .attribute(key, "media")
                .is_some_and(|media| !media_matches(media, viewport))
        {
            return;
        }
        if name == "link" {
            let rel = document.attribute(key, "rel").unwrap_or_default();
            let is = |kind: &str| {
                rel.split_ascii_whitespace()
                    .any(|word| word.eq_ignore_ascii_case(kind))
            };
            if !is("stylesheet") || is("alternate") || document.has_attribute(key, "disabled") {
                return;
            }
        }
        at(key, name);
    });
}

/// The text of each stylesheet below `root` in order, or `None` for one
/// that is not in the document but is to be had.
pub(crate) fn texts<'a>(
    document: &'a Document,
    root: NodeKey,
    viewport: (u32, u32),
    sources: &'a Sources<'_>,
) -> Vec<Option<Cow<'a, str>>> {
    let mut texts = Vec::new();
    each_sheet(document, root, viewport, |key, name| {
        if name == "style" {
            texts.push(Some(match sources.owned.get(&key) {
                Some(css) => Cow::Borrowed(css.as_str()),
                None => Cow::Owned(document.text_content(key)),
            }));
        } else if let Some(href) = document.attribute(key, "href")
            && (sources.external)(None, href.trim()).is_some()
        {
            texts.push(None);
        }
    });
    texts.extend(
        sources
            .adopted
            .iter()
            .map(|css| Some(Cow::Borrowed(css.as_str()))),
    );
    texts
}

/// A few bits of each id, class and tag, by which most of the rules that ask
/// for one that is not there are passed over.
#[derive(Clone, Copy, Default)]
pub(crate) struct Around([u64; 4]);

impl Around {
    /// All bits, for when what is around is not known.
    pub const ANY: Self = Self([u64::MAX; 4]);

    fn of<'a>(keys: impl Iterator<Item = &'a RuleKey>) -> Self {
        let mut bits = Self::default();
        for key in keys {
            match key {
                RuleKey::Id(id) => bits.add(1, id),
                RuleKey::Class(class) => bits.add(2, class),
                RuleKey::Tag(tag) => bits.add(3, tag),
                RuleKey::Any => {}
            }
        }
        bits
    }

    fn add(&mut self, kind: u64, name: &str) {
        let hash = name.bytes().fold(kind, |hash, byte| {
            (hash ^ u64::from(byte.to_ascii_lowercase())).wrapping_mul(0x0100_0000_01b3)
        });
        let hash = hash ^ (hash >> 29);
        for bit in [hash & 255, (hash >> 8) & 255] {
            self.0[(bit >> 6) as usize] |= 1 << (bit & 63);
        }
    }

    /// With an element that is around too.
    pub fn and(mut self, document: &Document, key: NodeKey) -> Self {
        if let Some(name) = document.local_name(key) {
            self.add(3, name);
        }
        if let Some(id) = document.attribute(key, "id") {
            self.add(1, id);
        }
        for class in document.classes(key) {
            self.add(2, class);
        }
        self
    }

    fn has(&self, needed: &Self) -> bool {
        std::iter::zip(self.0, needed.0).all(|(has, needed)| has & needed == needed)
    }
}

/// Rules by what the element they are for must have, so that each element
/// is only held against the few that could match it.
#[derive(Default)]
pub(crate) struct Index {
    rules: Vec<Rule>,
    ids: HashMap<String, Vec<usize>>,
    classes: HashMap<String, Vec<usize>>,
    tags: HashMap<String, Vec<usize>>,
    any: Vec<usize>,
    /// The attributes named in brackets in the selectors, those the reader
    /// cannot be sure of included.
    attributes: Vec<String>,
}

impl Index {
    fn of(rules: Vec<Rule>) -> Self {
        let mut index = Self::default();
        for (at, rule) in rules.iter().enumerate() {
            match rule.selector.key() {
                RuleKey::Id(id) => index.ids.entry(id).or_default(),
                RuleKey::Class(class) => index.classes.entry(class).or_default(),
                RuleKey::Tag(tag) => index.tags.entry(tag).or_default(),
                RuleKey::Any => &mut index.any,
            }
            .push(at);
        }
        let mut attributes = Vec::new();
        for selector in rules.iter().map(|rule| rule.selector.source()) {
            for part in selector.split('[').skip(1) {
                let name = part.trim_start().split(|c: char| {
                    !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_') && c.is_ascii()
                });
                let name = name.map(str::to_ascii_lowercase).next().unwrap_or_default();
                // One written with escapes could be any.
                let escaped = part
                    .split(']')
                    .next()
                    .is_some_and(|part| part.contains('\\'));
                let name = if escaped { "*".to_owned() } else { name };
                if !attributes.contains(&name) {
                    attributes.push(name);
                }
            }
        }
        Self {
            rules,
            attributes,
            ..index
        }
    }

    /// Whether a selector may ask about the attribute.
    pub fn asks_about(&self, name: &str) -> bool {
        self.attributes
            .iter()
            .any(|known| known == "*" || known.eq_ignore_ascii_case(name))
    }

    /// Every declaration of one stylesheet.
    pub fn whole(css: &str, viewport: (u32, u32)) -> Self {
        let mut sheet = Sheet::new(viewport, &|_, _| None);
        sheet.whole = true;
        sheet.whole(css, None);
        Self::of(sheet.rules)
    }

    /// Every declaration of all the stylesheets below `root`.
    pub fn all(
        document: &Document,
        root: NodeKey,
        viewport: (u32, u32),
        sources: &Sources<'_>,
    ) -> Self {
        let mut sheet = Sheet::new(viewport, sources.external);
        sheet.whole = true;
        sheet.add(document, root, sources);
        Self::of(sheet.rules)
    }

    pub fn each(
        &self,
        document: &Document,
        key: NodeKey,
        name: &str,
        around: &Around,
        mut at: impl FnMut(&Rule),
    ) {
        let mut look = |rules: Option<&Vec<usize>>| {
            for rule in rules.into_iter().flatten() {
                let rule = &self.rules[*rule];
                if around.has(&rule.around) && rule.selector.matches_element(document, key) {
                    at(rule);
                }
            }
        };
        look(Some(&self.any));
        look(self.tags.get(&*lower(name)));
        if !self.ids.is_empty()
            && let Some(id) = document.attribute(key, "id")
        {
            look(self.ids.get(&*lower(id)));
        }
        if !self.classes.is_empty() {
            for class in document.classes(key) {
                look(self.classes.get(&*lower(class)));
            }
        }
    }
}

/// In lower case, which most names are in already.
fn lower(name: &str) -> Cow<'_, str> {
    if name.bytes().any(|byte| byte.is_ascii_uppercase()) {
        Cow::Owned(name.to_ascii_lowercase())
    } else {
        Cow::Borrowed(name)
    }
}

/// Read a declaration, when it is one of `display` or `visibility` and its
/// value is one a browser would take.
fn declaration(text: &str) -> Option<Declaration> {
    let (name, value) = text.split_once(':')?;
    let name = name.trim();
    let display = name.eq_ignore_ascii_case("display");
    if !display && !name.eq_ignore_ascii_case("visibility") {
        return None;
    }
    let value = value.trim().to_ascii_lowercase();
    let (value, important) = match value.split_once('!') {
        Some((value, flag)) if flag.trim() == "important" => (value.trim(), true),
        Some(_) => return None,
        None => (value.as_str(), false),
    };
    let property = match value {
        "initial" | "inherit" | "unset" | "revert" | "revert-layer" if display => {
            Property::Display(Display::Other)
        }
        "inherit" | "unset" | "revert" | "revert-layer" => Property::Visibility(None),
        "none" if display => Property::Display(Display::None),
        _ if display
            && value
                .split_ascii_whitespace()
                .next()
                .is_some_and(is_display) =>
        {
            Property::Display(Display::of(value))
        }
        "visible" | "initial" if !display => Property::Visibility(Some(true)),
        "hidden" | "collapse" if !display => Property::Visibility(Some(false)),
        _ => return None,
    };
    Some(Declaration {
        property,
        important,
    })
}

pub(crate) fn is_display(word: &str) -> bool {
    word.starts_with("inline")
        || word.starts_with("table")
        || word.starts_with("ruby")
        || word.starts_with("-webkit-")
        || matches!(
            word,
            "block" | "flex" | "grid" | "contents" | "flow" | "flow-root" | "list-item" | "math"
        )
}

/// Whether an `@supports` condition is taken to hold. A modern browser has
/// what most ask for. One that asks for what is missing, or for another
/// engine's own properties, does not hold.
fn supported(condition: &str) -> bool {
    let condition = condition.to_ascii_lowercase();
    !condition
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
        .any(|word| {
            word == "not"
                || word == "-webkit-touch-callout"
                || word.starts_with("-moz-")
                || word.starts_with("-ms-")
        })
}

/// The index of the first byte from `at` that `stops` takes, outside quotes,
/// brackets and escapes, or the end of the text.
fn find(text: &str, at: usize, stops: impl Fn(u8) -> bool) -> usize {
    let bytes = text.as_bytes();
    let mut quote = None;
    let mut brackets = 0usize;
    let mut i = at;
    while i < bytes.len() {
        let byte = bytes[i];
        if byte == b'\\' {
            i += 2;
            continue;
        }
        match (quote, byte) {
            (Some(open), _) => {
                if byte == open {
                    quote = None;
                }
            }
            (None, _) if brackets == 0 && stops(byte) => return i,
            (None, b'"' | b'\'') => quote = Some(byte),
            (None, b'(' | b'[') => brackets += 1,
            (None, b')' | b']') => brackets = brackets.saturating_sub(1),
            _ => {}
        }
        i += 1;
    }
    bytes.len()
}

/// The index of the brace that closes the one at `open`, or the end.
fn closing(css: &str, open: usize) -> usize {
    let mut depth = 1;
    let mut at = open + 1;
    loop {
        at = find(css, at, |byte| matches!(byte, b'{' | b'}'));
        match css.as_bytes().get(at) {
            Some(b'{') => depth += 1,
            Some(_) => depth -= 1,
            None => return css.len(),
        }
        if depth == 0 {
            return at;
        }
        at += 1;
    }
}

/// The parts of `text` between separators, trimmed.
pub(crate) fn split(text: &str, separator: u8) -> impl Iterator<Item = &str> {
    let mut at = Some(0);
    std::iter::from_fn(move || {
        let from = at?;
        let end = find(text, from, |byte| byte == separator);
        at = (end < text.len()).then_some(end + 1);
        Some(text[from..end].trim())
    })
}

/// What follows `word` at the start of `text`, in either case.
fn strip_word<'a>(text: &'a str, word: &str) -> Option<&'a str> {
    text.get(..word.len())
        .filter(|start| start.eq_ignore_ascii_case(word))
        .map(|_| &text[word.len()..])
}

fn strip_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some((before, after)) = rest.split_once("/*") {
        out.push_str(before);
        out.push(' ');
        rest = after.split_once("*/").map_or("", |(_, after)| after);
    }
    out.push_str(rest);
    out
}

/// Whether a media query list holds for a screen of this size. A query that
/// asks for something unknown does not hold, and nor does its opposite.
fn media_matches(list: &str, viewport: (u32, u32)) -> bool {
    let list = list.to_ascii_lowercase();
    let list = list.split_ascii_whitespace().collect::<Vec<_>>().join(" ");
    list.is_empty() || split(&list, b',').any(|query| query_holds(query, viewport) == Some(true))
}

/// Whether one query holds, or `None` when it cannot be told.
fn query_holds(query: &str, viewport: (u32, u32)) -> Option<bool> {
    let (negated, query) = match query.strip_prefix("not ") {
        Some(rest) => (true, rest),
        None => (false, query.strip_prefix("only ").unwrap_or(query)),
    };
    let mut holds = Some(true);
    for term in query.split(" and ") {
        let term = match term {
            "all" | "screen" => Some(true),
            "print" | "speech" => Some(false),
            _ => term
                .strip_prefix('(')
                .and_then(|term| term.strip_suffix(')'))
                .and_then(|term| feature_holds(term.trim(), viewport)),
        };
        holds = match (holds, term) {
            (Some(false), _) | (_, Some(false)) => Some(false),
            (Some(true), Some(true)) => Some(true),
            _ => None,
        };
    }
    holds.map(|holds| holds != negated)
}

fn feature_holds(feature: &str, viewport: (u32, u32)) -> Option<bool> {
    let size = |name: &str| match name {
        "width" => Some(f64::from(viewport.0)),
        "height" => Some(f64::from(viewport.1)),
        _ => None,
    };
    if let Some((name, value)) = feature.split_once(':') {
        let (name, value) = (name.trim(), value.trim());
        if let Some(name) = name.strip_prefix("min-") {
            return Some(size(name)? >= length(value)?);
        }
        if let Some(name) = name.strip_prefix("max-") {
            return Some(size(name)? <= length(value)?);
        }
        return match name {
            "width" | "height" => Some(size(name)? == length(value)?),
            "orientation" => {
                let portrait = viewport.1 >= viewport.0;
                Some(value == if portrait { "portrait" } else { "landscape" })
            }
            "prefers-color-scheme" => Some(value == "light"),
            "prefers-reduced-motion" => Some(value == "no-preference"),
            "hover" | "any-hover" => Some(value == "hover"),
            "pointer" | "any-pointer" => Some(value == "fine"),
            _ => None,
        };
    }
    if matches!(feature, "hover" | "any-hover" | "pointer" | "any-pointer") {
        return Some(true);
    }
    // A range: `width >= 600px`, or `400px <= width < 700px`.
    let mut rest = feature;
    let mut left = None;
    let mut compared = false;
    loop {
        let end = rest.find(['<', '>', '=']).unwrap_or(rest.len());
        let term = rest[..end].trim();
        let right = size(term).or_else(|| length(term))?;
        if let Some((value, operator)) = left {
            compared = true;
            let holds = match operator {
                "<" => value < right,
                "<=" => value <= right,
                ">" => value > right,
                ">=" => value >= right,
                "=" => value == right,
                _ => return None,
            };
            if !holds {
                return Some(false);
            }
        }
        if end == rest.len() {
            return compared.then_some(true);
        }
        let after = rest[end..].trim_start_matches(['<', '>', '=']);
        left = Some((right, &rest[end..rest.len() - after.len()]));
        rest = after;
    }
}

/// A length in pixels. Media queries take an `em` as 16 of them.
fn length(value: &str) -> Option<f64> {
    let digits = value.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let number: f64 = digits.parse().ok()?;
    match &value[digits.len()..] {
        "px" => Some(number),
        "em" | "rem" => Some(number * 16.0),
        "" if number == 0.0 => Some(0.0),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_queries_follow_the_viewport() {
        let holds = |query| media_matches(query, (1280, 720));
        for query in [
            "",
            "screen",
            "(min-width: 1000px)",
            "print, (max-width: 1280px)",
            "only screen and (min-width: 40em)",
            "not print",
            "(width >= 600px)",
            "(600px <= width < 1281px)",
            "(orientation: landscape) and (hover)",
        ] {
            assert!(holds(query), "{query}");
        }
        for query in [
            "print",
            "(max-width: 600px)",
            "screen and (min-width: 2000px)",
            "(prefers-color-scheme: dark)",
            "(width < 600px)",
            "(400px <= width <= 700px)",
            "(something-unknown: 1)",
            "not (something-unknown: 1)",
            "(width)",
            "(",
        ] {
            assert!(!holds(query), "{query}");
        }
        assert!(media_matches("(max-width: 600px)", (375, 812)));
    }

    #[test]
    fn only_values_a_browser_takes_are_read() {
        let read = |text| declaration(text).map(|d| (d.property, d.important));
        assert_eq!(
            read("DISPLAY : None ! important"),
            Some((Property::Display(Display::None), true))
        );
        assert_eq!(
            read("display: inline flex"),
            Some((Property::Display(Display::InlineArranged), false))
        );
        for (text, display) in [
            ("display: block", Display::Block),
            ("display: block grid", Display::Arranged),
            ("display: -webkit-flex", Display::Arranged),
            ("display: inline-block", Display::Other),
            ("display: contents", Display::Contents),
            ("display: unset", Display::Other),
        ] {
            assert_eq!(read(text), Some((Property::Display(display), false)));
        }
        assert_eq!(
            read("visibility:hidden"),
            Some((Property::Visibility(Some(false)), false))
        );
        for text in [
            "display: bogus",
            "display: var(--x)",
            "display:",
            "visibility: none",
            "color: red",
        ] {
            assert_eq!(read(text), None, "{text}");
        }
    }

    #[test]
    fn unfinished_and_odd_css_ends() {
        for css in [
            "",
            "}",
            "}}{",
            "{",
            "a{",
            "a{display:none",
            "@media",
            "@media{",
            "a{b{c{",
            "\\",
            "a[x='",
            "é{display:none}",
            "a{\\é",
            "&{&{&{&{display:none}}}}",
        ] {
            Sheet::new((1280, 720), &|_, _| None).whole(css, None);
        }
        Sheet::new((1280, 720), &|_, _| None).whole(&"a,b{&&".repeat(200), None);
    }

    #[test]
    fn external_sheets_are_asked_for_and_applied_in_place() {
        let sheets = HashMap::from_iter([
            (
                "/a.css",
                "@layer x; @import 'b.css' screen; @import url(p.css) print; .a { display: none } @import 'late.css';",
            ),
            (
                "/b.css",
                "@import \"a.css\"; @import url( 'c.css' ) layer(low) supports(display: grid); .b { display: none }",
            ),
            (
                "/c.css",
                ".c { display: none } .b { display: block !important }",
            ),
            ("/last.css", ".a.shown { display: block }"),
        ]);
        let asked = std::cell::RefCell::new(Vec::new());
        let external = |from: Option<&str>, reference: &str| {
            asked
                .borrow_mut()
                .push(format!("{} {reference}", from.unwrap_or("-")));
            let url = format!("/{}", reference.trim_start_matches('/'));
            let css = *sheets.get(url.as_str())?;
            Some((url, Arc::from(css)))
        };
        let document = crate::parse_html(
            b"<link rel=stylesheet href=/a.css><link rel='alternate stylesheet' href=no.css>\
              <link rel=stylesheet media=print href=no.css><link rel=preload href=no.css>\
              <link rel=stylesheet disabled href=no.css><style>@import '/last.css';</style>\
              <p class=a>a<p class='a shown'>shown<p class=b>b<p class=c>c<p class=late>late<p class=o>owned",
        )
        .document;
        let adopted = [".o { display: none }".to_owned()];
        let sources = Sources {
            external: &external,
            owned: &HashMap::default(),
            adopted: &adopted,
        };
        let styles = Styles::of(&document, (1280, 720), &sources);
        assert_eq!(
            crate::to_visible_text(&document, &styles),
            "shown\nb\nlate\n"
        );
        assert_eq!(
            asked.take(),
            [
                "- /a.css",
                "/a.css b.css",
                "/b.css a.css",
                "/b.css c.css",
                "- /last.css"
            ]
        );
    }
}
