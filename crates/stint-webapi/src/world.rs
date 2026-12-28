//! The world a realm's scripts act on: the document, what is queued, who
//! is listening, and what is timed.
//!
//! A [`World`] is the one place the native functions and the engine's own
//! code share. Native functions borrow it for as long as it takes to read
//! or write what they need, never across a call into JavaScript, so a
//! script can never catch the world half-done.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant, SystemTime};

use stint_dom::{Arena, Document, HTML_NAMESPACE, HtmlParser, NodeKey, NodeKind};
use v8::{Function, Global, Object, ObjectTemplate, Value};

use crate::realm::RealmOptions;

/// How far the document has got.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ReadyState {
    /// Still parsing.
    #[default]
    Loading,
    /// Parsed; deferred scripts and the load event may still be pending.
    Interactive,
    /// Done.
    Complete,
}

impl ReadyState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Loading => "loading",
            Self::Interactive => "interactive",
            Self::Complete => "complete",
        }
    }
}

impl std::fmt::Display for ReadyState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A level `console` speaks at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Level {
    Log,
    Info,
    Warn,
    Error,
    Debug,
    /// An exception nobody caught.
    Uncaught,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Log => "log",
            Self::Info => "info",
            Self::Warn => "warn",
            Self::Error => "error",
            Self::Debug => "debug",
            Self::Uncaught => "uncaught",
        }
    }
}

/// One thing a script said through `console`, or one exception it let go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsoleEntry {
    pub level: Level,
    pub text: String,
}

/// What an event is aimed at: the window, or a node.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    Window,
    Node(NodeKey),
}

/// Where a script's code comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// The text of the element, or of a fetched external script.
    Inline(String),
    /// A URL to fetch, resolved against the document's.
    External(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScriptKind {
    Classic,
    Module,
    ImportMap,
}

/// A script element waiting to run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Script {
    pub key: NodeKey,
    pub source: Source,
    pub kind: ScriptKind,
}

/// How a listener listens.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Listen {
    /// In the capture phase rather than while bubbling.
    pub capture: bool,
    /// Removed after its first call.
    pub once: bool,
    /// Kept from calling `preventDefault`.
    pub passive: bool,
    /// Set through an `on*` property or attribute; one per target and type.
    pub handler: bool,
}

/// A function registered for one type of event on one target.
#[derive(Debug, Clone)]
pub struct Listener {
    pub id: u64,
    pub callback: Global<Function>,
    /// The flags it was registered with.
    pub how: Listen,
}

/// What a live collection lists. See [`crate::collection`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Collection {
    /// The elements that are children of the node.
    Children(NodeKey),
    /// Every child of the node.
    ChildNodes(NodeKey),
    /// The elements below `root` with this tag name, the root not among
    /// them; `*` for all of them.
    Tag { root: NodeKey, tag: String },
    /// The elements below `root` in this namespace with this local name;
    /// an empty namespace is none, `*` for all of them.
    TagNs {
        root: NodeKey,
        namespace: String,
        local: String,
    },
    /// The elements below `root` whose classes include each of these.
    Class { root: NodeKey, class: String },
    /// The elements in the document with this `name` attribute.
    Name(String),
    /// The `a` elements in the document with a `name`.
    Anchors,
    /// The `a` and `area` elements in the document with an `href`.
    Links,
    /// The nodes there were when a script asked: what `querySelectorAll`
    /// answers, which does not change after.
    Fixed(Vec<NodeKey>),
}

impl Collection {
    /// What it lists in `document` now.
    pub fn items(&self, document: &Document) -> Vec<NodeKey> {
        // `subtree` lists what is below the root; the root is not among them.
        let below = |root: NodeKey| {
            document
                .subtree(root)
                .filter(|node| document.is_element(*node))
        };
        let document_root = document.document_node();
        match self {
            Self::Children(node) => document.child_elements(*node).collect(),
            Self::ChildNodes(node) => document.children(*node).collect(),
            Self::Tag { root, tag } => match tag.as_str() {
                "*" => below(*root).collect(),
                tag => document
                    .elements_by_tag_name(*root, tag)
                    .into_iter()
                    .filter(|node| node != root)
                    .collect(),
            },
            Self::TagNs {
                root,
                namespace,
                local,
            } => below(*root)
                .filter(|node| {
                    document
                        .namespace(*node)
                        .is_some_and(|ns| &**ns == namespace.as_str())
                        && (local == "*"
                            || document
                                .local_name(*node)
                                .is_some_and(|name| &**name == local.as_str()))
                })
                .collect(),
            Self::Class { root, class } => {
                let wanted: Vec<&str> = class.split_ascii_whitespace().collect();
                below(*root)
                    .filter(|node| {
                        wanted
                            .iter()
                            .all(|wanted| document.classes(*node).any(|class| class == *wanted))
                    })
                    .collect()
            }
            Self::Name(name) => below(document_root)
                .filter(|node| document.attribute(*node, "name") == Some(name.as_str()))
                .collect(),
            Self::Anchors => below(document_root)
                .filter(|node| {
                    document.is_html_element(*node, "a") && document.has_attribute(*node, "name")
                })
                .collect(),
            Self::Links => below(document_root)
                .filter(|node| {
                    (document.is_html_element(*node, "a")
                        || document.is_html_element(*node, "area"))
                        && document.has_attribute(*node, "href")
                })
                .collect(),
            Self::Fixed(nodes) => nodes.clone(),
        }
    }
}

/// What a live collection last listed, and the document version that
/// made it current.
struct Live {
    version: std::cell::Cell<u64>,
    items: std::cell::RefCell<Vec<NodeKey>>,
}

/// A pending `setTimeout` or `setInterval`.
pub struct Timer {
    pub id: u32,
    pub callback: Global<Function>,
    pub args: Vec<Global<Value>>,
    pub due: Instant,
    /// The repeat, for an interval.
    pub every: Option<Duration>,
    /// A `requestAnimationFrame` callback, which is handed the time.
    pub frame: bool,
}

/// Pointer and keyboard details an event carries.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Input {
    pub detail: i32,
    pub key: String,
    pub code: String,
    pub key_code: u32,
    pub screen_x: f64,
    pub screen_y: f64,
    pub client_x: f64,
    pub client_y: f64,
    pub button: i32,
    pub buttons: u32,
    pub ctrl_key: bool,
    pub shift_key: bool,
    pub alt_key: bool,
    pub meta_key: bool,
}

/// One event, from its creation to the end of its dispatch.
pub struct EventData {
    /// The interface its wrapper shows: `Event`, `MouseEvent`, ...
    pub interface: Interface,
    pub kind: String,
    pub bubbles: bool,
    pub cancelable: bool,
    pub detail: Option<Global<Value>>,
    pub input: Input,
    /// Milliseconds since the realm was created.
    pub time_stamp: f64,
    pub target: Option<Target>,
    pub current_target: Option<Target>,
    /// 0 none, 1 capturing, 2 at target, 3 bubbling.
    pub phase: u8,
    pub stopped: bool,
    pub stopped_immediately: bool,
    pub default_prevented: bool,
    pub in_dispatch: bool,
    /// Whether the engine, rather than a script, made it.
    pub trusted: bool,
}

impl EventData {
    /// A fresh event of `kind`, not yet dispatched.
    pub fn new(
        interface: Interface,
        kind: String,
        bubbles: bool,
        cancelable: bool,
        time_stamp: f64,
    ) -> Self {
        Self {
            interface,
            kind,
            bubbles,
            cancelable,
            detail: None,
            input: Input::default(),
            time_stamp,
            target: None,
            current_target: None,
            phase: 0,
            stopped: false,
            stopped_immediately: false,
            default_prevented: false,
            in_dispatch: false,
            trusted: false,
        }
    }
}

/// The interfaces a realm has, one prototype each.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Interface {
    #[default]
    EventTarget,
    Node,
    Document,
    HtmlDocument,
    CharacterData,
    Text,
    Comment,
    DocumentFragment,
    DocumentType,
    ProcessingInstruction,
    Element,
    HtmlElement,
    Event,
    CustomEvent,
    UiEvent,
    MouseEvent,
    KeyboardEvent,
    Window,
    NodeList,
    HtmlCollection,
    DomTokenList,
    CssStyleDeclaration,
    Url,
    StyleSheetList,
    DomStringMap,
    Attr,
    NamedNodeMap,
    DomRect,
    DomRectList,
    DomException,
}

impl Interface {
    /// Every interface, in a stable order that matches a realm's tables.
    pub const ALL: [Interface; 30] = [
        Interface::EventTarget,
        Interface::Node,
        Interface::Document,
        Interface::HtmlDocument,
        Interface::CharacterData,
        Interface::Text,
        Interface::Comment,
        Interface::DocumentFragment,
        Interface::DocumentType,
        Interface::ProcessingInstruction,
        Interface::Element,
        Interface::HtmlElement,
        Interface::Event,
        Interface::CustomEvent,
        Interface::UiEvent,
        Interface::MouseEvent,
        Interface::KeyboardEvent,
        Interface::Window,
        Interface::NodeList,
        Interface::HtmlCollection,
        Interface::DomTokenList,
        Interface::CssStyleDeclaration,
        Interface::Url,
        Interface::StyleSheetList,
        Interface::DomStringMap,
        Interface::Attr,
        Interface::NamedNodeMap,
        Interface::DomRect,
        Interface::DomRectList,
        Interface::DomException,
    ];

    /// Its position in [`Interface::ALL`].
    pub fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|interface| *interface == self)
            .expect("listed")
    }

    /// The name JavaScript knows it by.
    pub fn name(self) -> &'static str {
        match self {
            Self::EventTarget => "EventTarget",
            Self::Node => "Node",
            Self::Document => "Document",
            Self::HtmlDocument => "HTMLDocument",
            Self::CharacterData => "CharacterData",
            Self::Text => "Text",
            Self::Comment => "Comment",
            Self::DocumentFragment => "DocumentFragment",
            Self::DocumentType => "DocumentType",
            Self::ProcessingInstruction => "ProcessingInstruction",
            Self::Element => "Element",
            Self::HtmlElement => "HTMLElement",
            Self::Event => "Event",
            Self::CustomEvent => "CustomEvent",
            Self::UiEvent => "UIEvent",
            Self::MouseEvent => "MouseEvent",
            Self::KeyboardEvent => "KeyboardEvent",
            Self::Window => "Window",
            Self::NodeList => "NodeList",
            Self::HtmlCollection => "HTMLCollection",
            Self::DomTokenList => "DOMTokenList",
            Self::CssStyleDeclaration => "CSSStyleDeclaration",
            Self::Url => "URL",
            Self::StyleSheetList => "StyleSheetList",
            Self::DomStringMap => "DOMStringMap",
            Self::Attr => "Attr",
            Self::NamedNodeMap => "NamedNodeMap",
            Self::DomRect => "DOMRect",
            Self::DomRectList => "DOMRectList",
            Self::DomException => "DOMException",
        }
    }

    /// The interface it inherits from.
    pub fn parent(self) -> Option<Interface> {
        match self {
            Self::Node | Self::Window => Some(Self::EventTarget),
            Self::Document => Some(Self::Node),
            Self::HtmlDocument => Some(Self::Document),
            Self::CharacterData
            | Self::DocumentFragment
            | Self::DocumentType
            | Self::Element
            | Self::Attr => Some(Self::Node),
            Self::ProcessingInstruction => Some(Self::CharacterData),
            Self::Text | Self::Comment => Some(Self::CharacterData),
            Self::HtmlElement => Some(Self::Element),
            Self::CustomEvent | Self::UiEvent => Some(Self::Event),
            Self::MouseEvent | Self::KeyboardEvent => Some(Self::UiEvent),
            Self::EventTarget
            | Self::Event
            | Self::NodeList
            | Self::HtmlCollection
            | Self::DomTokenList
            | Self::CssStyleDeclaration
            | Self::Url
            | Self::StyleSheetList
            | Self::DomStringMap
            | Self::NamedNodeMap
            | Self::DomRect
            | Self::DomRectList
            | Self::DomException => None,
        }
    }

    /// The most specific interface for `key`.
    pub fn for_node(document: &Document, key: NodeKey) -> Option<Interface> {
        Some(match document.kind(key)? {
            NodeKind::Document => Self::HtmlDocument,
            NodeKind::DocumentType => Self::DocumentType,
            NodeKind::ProcessingInstruction => Self::ProcessingInstruction,
            NodeKind::Comment => Self::Comment,
            NodeKind::Text => Self::Text,
            NodeKind::Fragment => Self::DocumentFragment,
            NodeKind::Element => {
                let html = document
                    .namespace(key)
                    .is_some_and(|ns| &**ns == HTML_NAMESPACE);
                if html {
                    Self::HtmlElement
                } else {
                    Self::Element
                }
            }
        })
    }
}

/// The prototypes and templates a realm built, kept for making wrappers.
pub struct Interfaces {
    prototypes: Vec<Global<Object>>,
    constructors: Vec<Global<Function>>,
    /// The instance templates, which carry each interface's accessors.
    instances: Vec<Global<ObjectTemplate>>,
    /// Makes the plain part of a wrapper: three internal fields, nothing else.
    wrapper: Global<ObjectTemplate>,
}

impl Interfaces {
    /// Capture what the realm built. The vectors follow [`Interface::ALL`].
    pub fn new(
        prototypes: Vec<Global<Object>>,
        constructors: Vec<Global<Function>>,
        instances: Vec<Global<ObjectTemplate>>,
        facets: crate::facets::Facets,
    ) -> Self {
        assert_eq!(prototypes.len(), Interface::ALL.len());
        assert_eq!(constructors.len(), Interface::ALL.len());
        assert_eq!(instances.len(), Interface::ALL.len());
        let crate::facets::Facets { wrapper } = facets;
        Self {
            prototypes,
            constructors,
            instances,
            wrapper,
        }
    }

    pub fn prototype(&self, interface: Interface) -> Global<Object> {
        self.prototypes[interface.index()].clone()
    }

    /// The constructor of `interface`, as published on the global object.
    pub fn constructor(&self, interface: Interface) -> Global<v8::Function> {
        self.constructors[interface.index()].clone()
    }

    /// The instance template of `interface`.
    pub fn instance(&self, interface: Interface) -> Global<ObjectTemplate> {
        self.instances[interface.index()].clone()
    }

    pub fn wrapper(&self) -> Global<ObjectTemplate> {
        self.wrapper.clone()
    }
}

/// The document, and what is still making it. There is one per realm,
/// so its size is not worth an indirection.
#[allow(clippy::large_enum_variant)]
enum Dom {
    Parsing(Box<HtmlParser>),
    Loaded(Document),
}

/// The most console entries kept; older ones are dropped.
const CONSOLE_LIMIT: usize = 5_000;

/// Everything one realm's scripts can reach.
pub struct World {
    pub handles: HashMap<String, v8::Global<v8::Value>>,
    pub modules: crate::modules::Graph,
    pub storage: crate::storage::Storage,
    /// The session's cookies, if it keeps any.
    pub cookies: Option<std::sync::Arc<dyn crate::cookies::Cookies>>,
    pub requests: std::collections::VecDeque<crate::resources::Pending>,
    /// The document's URL.
    pub url: String,
    pub referrer: String,
    pub user_agent: String,
    /// What `navigator.platform` says, such as `Win32`.
    pub platform: String,
    pub language: String,
    pub languages: Vec<String>,
    /// Whether `navigator.webdriver` is true.
    pub webdriver: bool,
    /// The viewport, as `(width, height)`.
    pub viewport: (u32, u32),
    /// What `window.name` holds.
    pub window_name: String,
    started_at: Instant,
    /// The same moment on the wall clock, for `performance.timeOrigin`.
    created: SystemTime,
    dom: Dom,
    ready_state: ReadyState,
    /// `<script>` elements in document order, as the parser created them.
    scripts: Vec<NodeKey>,
    /// How many of the parser's scripts have been noted.
    seen: usize,
    /// Parser scripts whose end tag has been seen.
    closed: HashSet<NodeKey>,
    started: HashSet<NodeKey>,
    inert: HashSet<NodeKey>,
    /// Script elements scripts inserted, waiting to be fetched and run.
    queued: Vec<NodeKey>,
    /// `document.write` output waiting for the parser.
    writes: Vec<String>,
    current_script: Option<NodeKey>,
    external: HashMap<NodeKey, String>,
    listeners: HashMap<(Target, String), Vec<Listener>>,
    next_listener: u64,
    timers: Vec<Timer>,
    next_timer: u32,
    events: Arena<EventData>,
    /// What the realm keeps that is neither a node nor an event.
    pub(crate) platform_objects: crate::platform::Store,
    console: Vec<ConsoleEntry>,
    pub(crate) interfaces: Option<Interfaces>,
    objects: HashMap<String, Global<v8::Object>>,
    /// The live collections scripts read, by what each lists.
    collections: std::cell::RefCell<HashMap<Collection, Live>>,
    /// What each interface's accessors do. See [`crate::accessor`].
    pub(crate) accessors: crate::accessor::Table,
}

impl World {
    /// A world with an empty document, ready to be fed.
    pub fn new(options: &RealmOptions) -> Self {
        Self {
            handles: Default::default(),
            modules: Default::default(),
            url: options.url.clone(),
            requests: Default::default(),
            storage: Default::default(),
            cookies: None,
            referrer: options.referrer.clone(),
            user_agent: options.user_agent.clone(),
            platform: options.platform.clone(),
            language: options.language.clone(),
            languages: options.languages.clone(),
            webdriver: options.webdriver,
            viewport: options.viewport,
            window_name: String::new(),
            started_at: Instant::now(),
            created: SystemTime::now(),
            dom: Dom::Parsing(Box::new(HtmlParser::new())),
            ready_state: ReadyState::Loading,
            scripts: Vec::new(),
            seen: 0,
            started: HashSet::new(),
            closed: HashSet::new(),
            inert: HashSet::new(),
            queued: Vec::new(),
            writes: Vec::new(),
            current_script: None,
            external: HashMap::new(),
            listeners: HashMap::new(),
            next_listener: 1,
            timers: Vec::new(),
            next_timer: 1,
            collections: std::cell::RefCell::new(HashMap::new()),
            accessors: crate::accessor::Table::default(),
            events: Arena::new(),
            platform_objects: crate::platform::Store::default(),
            console: Vec::new(),
            interfaces: None,
            objects: HashMap::new(),
        }
    }

    pub(crate) fn install_interfaces(&mut self, interfaces: Interfaces) {
        self.interfaces = Some(interfaces);
    }

    /// The realm's prototypes. `None` until the realm is installed.
    pub fn interfaces(&self) -> Option<&Interfaces> {
        self.interfaces.as_ref()
    }

    /// Keep a window object such as `console` or `navigator` by name.
    pub fn set_object(&mut self, name: &str, object: Global<v8::Object>) {
        self.objects.insert(name.to_owned(), object);
    }

    /// A kept window object by name.
    pub fn object(&self, name: &str) -> Option<Global<v8::Object>> {
        self.objects.get(name).cloned()
    }

    /// Milliseconds since the realm was created.
    pub fn now(&self) -> f64 {
        self.started_at.elapsed().as_secs_f64() * 1_000.0
    }

    // ---- The document ----

    /// Read the document.
    pub fn with_document<R>(&self, f: impl FnOnce(&Document) -> R) -> R {
        match &self.dom {
            Dom::Parsing(parser) => parser.with_document(f),
            Dom::Loaded(document) => f(document),
        }
    }

    /// Change the document.
    pub fn with_document_mut<R>(&mut self, f: impl FnOnce(&mut Document) -> R) -> R {
        match &mut self.dom {
            Dom::Parsing(parser) => parser.with_document_mut(f),
            Dom::Loaded(document) => f(document),
        }
    }

    /// The document node itself.
    pub fn document_node(&self) -> NodeKey {
        self.with_document(Document::document_node)
    }

    /// Parse more of the document.
    pub fn feed(&mut self, bytes: &[u8]) {
        if let Dom::Parsing(parser) = &mut self.dom {
            parser.feed(bytes);
        }
    }

    /// Note every `<script>` the parser has created so far.
    pub fn sync_scripts(&mut self) {
        if let Dom::Parsing(parser) = &mut self.dom {
            let parser = parser.as_ref();
            while self.seen < parser.builder().script_count() {
                let Some(key) = parser.builder().script_at(self.seen) else {
                    break;
                };
                self.seen += 1;
                self.scripts.push(key);
                if parser.builder().is_started(key) {
                    self.started.insert(key);
                }
            }
            let open: Vec<NodeKey> = self
                .scripts
                .iter()
                .copied()
                .filter(|key| !self.closed.contains(key) && parser.builder().is_closed(*key))
                .collect();
            self.closed.extend(open);
        }
    }

    /// Whether the parser has seen the end tag of `key`, a script it made,
    /// so that the script's text is whole.
    pub fn is_closed(&self, key: NodeKey) -> bool {
        self.closed.contains(&key) || !self.is_parsing()
    }

    /// Whether `key` sits inside a `<template>`, where nothing runs.
    pub fn is_inert(&self, key: NodeKey) -> bool {
        if let Dom::Parsing(parser) = &self.dom {
            return parser.builder().is_inert(key);
        }
        self.inert.contains(&key)
    }

    /// Whether the parser is still at work.
    pub fn is_parsing(&self) -> bool {
        matches!(self.dom, Dom::Parsing(_))
    }

    /// End parsing. The document stays where scripts can reach it.
    pub fn finish_parsing(&mut self) {
        let parser = match std::mem::replace(&mut self.dom, Dom::Loaded(Document::new())) {
            Dom::Parsing(parser) => parser,
            Dom::Loaded(document) => {
                self.dom = Dom::Loaded(document);
                return;
            }
        };
        let parsed = parser.finish();
        self.started.extend(parsed.started);
        // Whatever the parser left open is as whole as it will be.
        self.closed.extend(&parsed.scripts);
        self.inert = parsed.inert;
        self.dom = Dom::Loaded(parsed.document);
    }

    /// Take the document out, once parsing is over, leaving an empty one.
    ///
    /// # Panics
    ///
    /// While the document is still being parsed.
    pub fn take_document(&mut self) -> Document {
        match std::mem::replace(&mut self.dom, Dom::Loaded(Document::new())) {
            Dom::Loaded(document) => document,
            Dom::Parsing(_) => panic!("take_document before finish_parsing"),
        }
    }

    pub fn ready_state(&self) -> ReadyState {
        self.ready_state
    }

    pub fn set_ready_state(&mut self, state: ReadyState) {
        self.ready_state = state;
    }

    // ---- Scripts ----

    /// The first script the parser created that has not run, in document
    /// order. Deferred scripts wait for the document; they come back as
    /// queued once [`World::finish_parsing`] has run.
    pub fn next_parser_script(&mut self) -> Option<Script> {
        let index = (0..self.scripts.len()).find(|index| {
            let key = self.scripts[*index];
            self.is_closed(key)
                && self.script(key).is_some()
                && !(self.is_parsing() && self.is_deferred(key))
        })?;
        let key = self.scripts[index];
        let script = self.script(key)?;
        self.started.insert(key);
        Some(script)
    }

    /// The first script element a script inserted that has not run. An
    /// external one, which a browser fetches while the parser goes on, is
    /// handed over only when `external` is set: an inline one runs as soon
    /// as the script that inserted it is done.
    pub fn next_queued_script(&mut self, external: bool) -> Option<Script> {
        // Chosen before it is marked started, which is what says it has run.
        let (index, script) = (0..self.queued.len()).find_map(|index| {
            let script = self.script(self.queued[index])?;
            (external || !matches!(script.source, Source::External(_))).then_some((index, script))
        })?;
        self.queued.remove(index);
        self.started.insert(script.key);
        Some(script)
    }

    /// Whether anything is queued to run.
    pub fn has_queued_scripts(&self) -> bool {
        !self.queued.is_empty()
    }

    /// How a script element would run, or `None` if it would not: a classic nomodule,
    /// an unknown type, already started, or inside a `<template>`.
    pub fn script(&self, key: NodeKey) -> Option<Script> {
        if self.started.contains(&key) || self.is_inert(key) {
            return None;
        }
        self.with_document(|document| {
            if !document.is_html_element(key, "script") {
                return None;
            }
            let mime = document.attribute(key, "type").unwrap_or("").trim();
            let kind = if mime.eq_ignore_ascii_case("module") {
                ScriptKind::Module
            } else if mime.eq_ignore_ascii_case("importmap") && !document.has_attribute(key, "src")
            {
                ScriptKind::ImportMap
            } else if !document.has_attribute(key, "nomodule")
                && (mime.is_empty() || is_script_type(mime))
            {
                ScriptKind::Classic
            } else {
                return None;
            };
            let source = if let Some(code) = self.external.get(&key) {
                Source::Inline(code.clone())
            } else if let Some(src) = document
                .attribute(key, "src")
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Source::External(self.resolve(src)?)
            } else {
                Source::Inline(document.text_content(key))
            };
            Some(Script { key, source, kind })
        })
    }

    /// Modules and external classic scripts with defer or async wait for parsing.
    pub fn is_deferred(&self, key: NodeKey) -> bool {
        self.with_document(|document| {
            let external = document
                .attribute(key, "src")
                .is_some_and(|src| !src.trim().is_empty());
            document
                .attribute(key, "type")
                .is_some_and(|t| t.trim().eq_ignore_ascii_case("module"))
                || external
                    && (document.has_attribute(key, "defer")
                        || document.has_attribute(key, "async"))
        })
    }

    /// Queue a script element a script inserted, to fetch and run.
    pub fn queue_script(&mut self, key: NodeKey) {
        if !self.queued.contains(&key) && !self.started.contains(&key) {
            self.queued.push(key);
        }
    }

    /// Move the scripts that waited for the document into the queue.
    pub fn queue_deferred_scripts(&mut self) {
        let deferred: Vec<NodeKey> = self
            .scripts
            .iter()
            .copied()
            .filter(|key| !self.started.contains(key) && self.script(*key).is_some())
            .collect();
        self.queued.extend(deferred);
    }

    /// Remember the code fetched for an external script.
    pub fn set_external_source(&mut self, key: NodeKey, code: String) {
        self.external.insert(key, code);
    }

    /// The script element running now, for `document.currentScript`.
    pub fn current_script(&self) -> Option<NodeKey> {
        self.current_script
    }

    pub fn set_current_script(&mut self, key: Option<NodeKey>) {
        self.current_script = key;
    }

    /// Queue text for the parser's input, as `document.write` does.
    pub fn write(&mut self, text: String) {
        self.writes.push(text);
    }

    /// Take everything `document.write` queued, oldest first.
    pub fn take_writes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.writes)
    }

    /// The document URL's host, for `document.domain`.
    pub fn host(&self) -> String {
        url::Url::parse(&self.url)
            .ok()
            .and_then(|url| url.host_str().map(str::to_owned))
            .unwrap_or_default()
    }

    /// The document's origin, as `window.origin` spells it.
    pub fn origin(&self) -> String {
        url::Url::parse(&self.url)
            .map(|url| url.origin().ascii_serialization())
            .unwrap_or_default()
    }

    /// Resolve `url` against the document's.
    pub fn resolve(&self, url: &str) -> Option<String> {
        let base = url::Url::parse(&self.url).ok()?;
        base.join(url).ok().map(|joined| joined.to_string())
    }

    // ---- Console ----

    pub fn log(&mut self, level: Level, text: String) {
        if self.console.len() >= CONSOLE_LIMIT {
            self.console.drain(..CONSOLE_LIMIT / 4);
        }
        self.console.push(ConsoleEntry { level, text });
    }

    /// Take everything said through `console` so far.
    pub fn take_console(&mut self) -> Vec<ConsoleEntry> {
        std::mem::take(&mut self.console)
    }

    // ---- Events ----

    /// Store an event and return the key of its slot.
    pub fn new_event(&mut self, data: EventData) -> NodeKey {
        self.events.insert(data)
    }

    pub fn event(&self, key: NodeKey) -> Option<&EventData> {
        self.events.get(key)
    }

    pub fn event_mut(&mut self, key: NodeKey) -> Option<&mut EventData> {
        self.events.get_mut(key)
    }

    /// The interface an event's wrapper should show.
    pub fn event_interface(&self, key: NodeKey) -> Interface {
        self.event(key)
            .map_or(Interface::Event, |event| event.interface)
    }

    /// The prototype a wrapper of `tag` for `key` shows.
    pub fn wrapper_interface(&self, tag: u32, key: NodeKey) -> Interface {
        match tag {
            crate::interop::NODE => self
                .with_document(|document| Interface::for_node(document, key))
                .unwrap_or(Interface::Node),
            crate::interop::EVENT => self.event_interface(key),
            crate::interop::PLATFORM => self
                .platform_objects
                .get(key)
                .map(crate::platform::Object::interface)
                .unwrap_or(Interface::EventTarget),
            _ => Interface::EventTarget,
        }
    }

    // ---- Listeners ----

    /// Register `callback` for `kind` on `target`. Returns its id.
    pub fn add_listener(
        &mut self,
        target: Target,
        kind: &str,
        callback: Global<Function>,
        how: Listen,
    ) -> u64 {
        let id = self.next_listener;
        self.next_listener += 1;
        let listeners = self.listeners.entry((target, kind.to_owned())).or_default();
        if how.handler {
            // An `on*` handler replaces the one before it.
            listeners.retain(|listener| !listener.how.handler);
        }
        listeners.push(Listener { id, callback, how });
        id
    }

    /// What is registered for `kind` on `target`, as id, capture flag and
    /// callback. Ids are what [`World::remove_listeners`] takes.
    pub fn listeners_with_ids(
        &self,
        target: Target,
        kind: &str,
    ) -> Vec<(u64, bool, Global<Function>)> {
        self.listeners
            .get(&(target, kind.to_owned()))
            .map(|listeners| {
                listeners
                    .iter()
                    .map(|listener| (listener.id, listener.how.capture, listener.callback.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Copies of the listeners for `kind` on `target` with this capture
    /// flag, in the order they were registered.
    pub fn listeners(&self, target: Target, kind: &str, capture: bool) -> Vec<Listener> {
        self.listeners
            .get(&(target, kind.to_owned()))
            .map(|listeners| {
                listeners
                    .iter()
                    .filter(|listener| listener.how.capture == capture)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Whether the listener with this id is still registered for `kind`
    /// on `target`.
    pub fn has_listener(&self, target: Target, kind: &str, id: u64) -> bool {
        self.listeners
            .get(&(target, kind.to_owned()))
            .is_some_and(|listeners| listeners.iter().any(|listener| listener.id == id))
    }

    /// The ids of the `on*` handlers for `kind` on `target`.
    pub fn handler_ids(&self, target: Target, kind: &str) -> Vec<u64> {
        self.listeners
            .get(&(target, kind.to_owned()))
            .map(|listeners| {
                listeners
                    .iter()
                    .filter(|listener| listener.how.handler)
                    .map(|listener| listener.id)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The `on*` handler for `kind` on `target`.
    pub fn handler(&self, target: Target, kind: &str) -> Option<Global<Function>> {
        self.listeners
            .get(&(target, kind.to_owned()))?
            .iter()
            .find(|listener| listener.how.handler)
            .map(|listener| listener.callback.clone())
    }

    /// Forget the listeners with these ids.
    pub fn remove_listeners(&mut self, target: Target, kind: &str, ids: &[u64]) {
        if let Some(listeners) = self.listeners.get_mut(&(target, kind.to_owned())) {
            listeners.retain(|listener| !ids.contains(&listener.id));
            if listeners.is_empty() {
                self.listeners.remove(&(target, kind.to_owned()));
            }
        }
    }

    /// Whether anything is registered for `kind` on `target`.
    pub fn has_listeners(&self, target: Target, kind: &str) -> bool {
        self.listeners.contains_key(&(target, kind.to_owned()))
    }

    // ---- Timers ----

    /// Register a timer to call `callback` with `args` after `delay`, and
    /// every `every` milliseconds when that is given.
    pub fn add_timer(
        &mut self,
        callback: Global<Function>,
        args: Vec<Global<Value>>,
        delay: f64,
        every: Option<f64>,
        frame: bool,
    ) -> u32 {
        let id = self.next_timer;
        self.next_timer += 1;
        let delay = if delay.is_finite() {
            delay.max(0.0)
        } else {
            0.0
        };
        self.timers.push(Timer {
            id,
            callback,
            args,
            due: Instant::now() + Duration::from_secs_f64(delay / 1_000.0),
            every: every.map(|every| {
                Duration::from_secs_f64(
                    if every.is_finite() {
                        every.max(1.0)
                    } else {
                        1.0
                    } / 1_000.0,
                )
            }),
            frame,
        });
        id
    }

    /// When the realm was made, in milliseconds since the Unix epoch:
    /// what `performance.timeOrigin` says.
    pub fn time_origin(&self) -> f64 {
        self.created
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0.0, |since| since.as_secs_f64() * 1_000.0)
    }

    /// The milliseconds since the realm was made, at `at`: what
    /// `performance.now()` says.
    pub fn elapsed(&self, at: Instant) -> f64 {
        at.duration_since(self.started_at).as_secs_f64() * 1_000.0
    }

    /// Cancel a timer. `true` if it was pending.
    pub fn clear_timer(&mut self, id: u32) -> bool {
        let before = self.timers.len();
        self.timers.retain(|timer| timer.id != id);
        before != self.timers.len()
    }

    /// When the next timer is due.
    pub fn next_deadline(&self) -> Option<Instant> {
        self.timers.iter().map(|timer| timer.due).min()
    }

    /// Whether any timer is pending.
    pub fn has_timers(&self) -> bool {
        !self.timers.is_empty()
    }

    // ---- Live collections ----

    /// How many items the collection lists now.
    pub fn collection_len(&self, what: &Collection) -> usize {
        self.with_collection(what, <[NodeKey]>::len)
    }

    /// The item at `index`, or `None` past the end.
    pub fn collection_at(&self, what: &Collection, index: usize) -> Option<NodeKey> {
        self.with_collection(what, |items| items.get(index).copied())
    }

    /// Read a collection's items as they are now. They are listed again
    /// when the document changed since they were last read.
    fn with_collection<R>(&self, what: &Collection, read: impl FnOnce(&[NodeKey]) -> R) -> R {
        let mut collections = self.collections.borrow_mut();
        let live = collections.entry(what.clone()).or_insert_with(|| Live {
            version: std::cell::Cell::new(u64::MAX),
            items: std::cell::RefCell::new(Vec::new()),
        });
        let version = self.with_document(Document::version);
        if live.version.get() != version {
            *live.items.borrow_mut() = self.with_document(|document| what.items(document));
            live.version.set(version);
        }
        read(&live.items.borrow())
    }

    /// Take a timer due at `now`, if there is one. An interval is set again
    /// before it is handed over.
    pub fn pop_due_timer(&mut self, now: Instant) -> Option<Timer> {
        let index = self
            .timers
            .iter()
            .enumerate()
            .filter(|(_, timer)| timer.due <= now)
            .min_by_key(|(_, timer)| timer.due)
            .map(|(index, _)| index)?;
        let mut timer = self.timers.remove(index);
        if let Some(every) = timer.every {
            self.timers.push(Timer {
                id: timer.id,
                callback: timer.callback.clone(),
                args: timer.args.clone(),
                due: now.max(timer.due) + every,
                every: Some(every),
                frame: timer.frame,
            });
            timer.every = None;
        }
        Some(timer)
    }

    /// How many timers are pending, animation frames included.
    pub fn pending_timers(&self) -> usize {
        self.timers.len()
    }
}

/// Whether a `type` attribute names a script Stint runs. MIME types are
/// case-insensitive.
pub fn is_script_type(kind: &str) -> bool {
    const RUNS: [&str; 6] = [
        "text/javascript",
        "application/javascript",
        "application/x-javascript",
        "application/ecmascript",
        "text/ecmascript",
        "text/jscript",
    ];
    let mime = kind.split(';').next().unwrap_or_default().trim();
    RUNS.iter().any(|runs| mime.eq_ignore_ascii_case(runs))
}
