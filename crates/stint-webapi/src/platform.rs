//! Platform objects: what an instance of an interface the realm keeps is,
//! when it is neither a node nor an event. A `URL` is one, and so is a
//! live `NodeList`.
//!
//! They live in one generational arena, keyed like nodes, and a script
//! holds one the same way it holds a node: through a wrapper that carries
//! the key, which stops meaning anything once the object is gone.

use rustc_hash::FxHashMap as HashMap;

use stint_dom::{Arena, NodeKey};
use url::Url;

use crate::world::{Collection, Interface};

/// A platform object.
pub enum Object {
    Url(Url),
    /// A `NodeList` listing what `Collection` says.
    NodeList(Collection),
    /// An `HTMLCollection` likewise.
    HtmlCollection(Collection),
    /// The document's style sheets, of which there are none until CSSOM.
    StyleSheetList,
    /// The `style` of an element, by the element's key.
    Style(NodeKey),
    /// What `getComputedStyle` answers for an element, or nothing for a
    /// pseudo-element, which has no style here.
    Computed(Option<NodeKey>),
    /// The `dataset` of an element.
    Dataset(NodeKey),
    /// The `classList` of an element.
    TokenList(NodeKey),
    /// The `attributes` of an element.
    Attributes(NodeKey),
    /// An `Attr`: an element's attribute as an object, or one not on an
    /// element yet.
    Attr(AttrData),
    /// A `DOMRect`.
    Rect(Rect),
    /// A `DOMRectList`: the rectangles it holds, each an object already.
    Rects(Vec<NodeKey>),
    /// A worker's `location`, which reads the realm's own URL.
    WorkerLocation,
    /// A worker's `navigator`, which reads what the realm says of itself.
    WorkerNavigator,
}

/// What an `Attr` stands for. While it is on an element the element's
/// attribute is what it reads; [`AttrData::value`] is what it keeps once
/// it is not.
#[derive(Clone, Debug, PartialEq)]
pub struct AttrData {
    pub element: Option<NodeKey>,
    /// Empty for none.
    pub namespace: String,
    pub prefix: Option<String>,
    pub local: String,
    pub value: String,
}

impl AttrData {
    /// Its qualified name: `prefix:local`, or the local name.
    pub fn qualified(&self) -> String {
        match &self.prefix {
            Some(prefix) => format!("{prefix}:{}", self.local),
            None => self.local.clone(),
        }
    }
}

/// A rectangle, in CSS pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Object {
    /// What it lists, when it is a collection.
    pub fn listing(&self) -> Option<Collection> {
        match self {
            Object::NodeList(what) | Object::HtmlCollection(what) => Some(what.clone()),
            Object::Url(_)
            | Object::StyleSheetList
            | Object::Style(_)
            | Object::Computed(_)
            | Object::Dataset(_)
            | Object::TokenList(_)
            | Object::Attributes(_)
            | Object::Attr(_)
            | Object::Rect(_)
            | Object::Rects(_)
            | Object::WorkerLocation
            | Object::WorkerNavigator => None,
        }
    }

    /// The element it hangs off, when it is a `style`, a `dataset`, a
    /// `classList` or an `attributes`.
    pub fn element(&self) -> Option<NodeKey> {
        match self {
            Object::Style(element)
            | Object::Dataset(element)
            | Object::TokenList(element)
            | Object::Attributes(element) => Some(*element),
            _ => None,
        }
    }

    /// The interface the object is an instance of.
    pub fn interface(&self) -> Interface {
        match self {
            Object::Url(_) => Interface::Url,
            Object::NodeList(_) => Interface::NodeList,
            Object::HtmlCollection(_) => Interface::HtmlCollection,
            Object::StyleSheetList => Interface::StyleSheetList,
            Object::Style(_) | Object::Computed(_) => Interface::CssStyleDeclaration,
            Object::Dataset(_) => Interface::DomStringMap,
            Object::TokenList(_) => Interface::DomTokenList,
            Object::Attributes(_) => Interface::NamedNodeMap,
            Object::Attr(_) => Interface::Attr,
            Object::Rect(_) => Interface::DomRect,
            Object::Rects(_) => Interface::DomRectList,
            Object::WorkerLocation => Interface::WorkerLocation,
            Object::WorkerNavigator => Interface::WorkerNavigator,
        }
    }
}

/// Every platform object the realm keeps.
#[derive(Default)]
pub struct Store {
    objects: Arena<Object>,
    /// The object made for each live collection, so that asking for it
    /// again gives the same one.
    collections: HashMap<(Interface, Collection), NodeKey>,
    /// Likewise for what hangs off an element.
    facets: HashMap<(Interface, NodeKey), NodeKey>,
    /// The `Attr` object of each of an element's attributes, by qualified
    /// name: the same object each time, as a browser's is.
    attrs: HashMap<(NodeKey, String), NodeKey>,
    computed: HashMap<Option<NodeKey>, NodeKey>,
    /// The document's style sheet list, once made.
    style_sheets: Option<NodeKey>,
    /// The worker's `location` and `navigator`, once made.
    singles: HashMap<Interface, NodeKey>,
}

impl Store {
    /// Keep `object`, and say under which key.
    pub fn insert(&mut self, object: Object) -> NodeKey {
        self.objects.insert(object)
    }

    pub fn get(&self, key: NodeKey) -> Option<&Object> {
        self.objects.get(key)
    }

    pub fn get_mut(&mut self, key: NodeKey) -> Option<&mut Object> {
        self.objects.get_mut(key)
    }

    /// The `URL` at `key`.
    pub fn url(&self, key: NodeKey) -> Option<&Url> {
        match self.get(key)? {
            Object::Url(url) => Some(url),
            _ => None,
        }
    }

    /// The `URL` at `key`, to change.
    pub fn url_mut(&mut self, key: NodeKey) -> Option<&mut Url> {
        match self.get_mut(key)? {
            Object::Url(url) => Some(url),
            _ => None,
        }
    }

    /// The document's style sheet list: the same object every time.
    pub fn style_sheets(&mut self) -> NodeKey {
        if let Some(key) = self.style_sheets {
            return key;
        }
        let key = self.insert(Object::StyleSheetList);
        self.style_sheets = Some(key);
        key
    }

    /// What `getComputedStyle` answers for an element: one object, since
    /// it always says what the style is now.
    pub fn computed(&mut self, element: Option<NodeKey>) -> NodeKey {
        if let Some(key) = self.computed.get(&element) {
            return *key;
        }
        let key = self.insert(Object::Computed(element));
        self.computed.insert(element, key);
        key
    }

    /// The one `location` or `navigator` a worker's global has: the same
    /// object every time.
    pub fn singleton(&mut self, interface: Interface) -> NodeKey {
        if let Some(key) = self.singles.get(&interface) {
            return *key;
        }
        let object = match interface {
            Interface::WorkerLocation => Object::WorkerLocation,
            Interface::WorkerNavigator => Object::WorkerNavigator,
            other => panic!("{:?} is not a realm's single object", other.name()),
        };
        let key = self.insert(object);
        self.singles.insert(interface, key);
        key
    }

    /// The object of `interface` hanging off the element: the same one
    /// every time, as `[SameObject]` says.
    pub fn facet(&mut self, interface: Interface, element: NodeKey) -> NodeKey {
        if let Some(key) = self.facets.get(&(interface, element)) {
            return *key;
        }
        let object = match interface {
            Interface::CssStyleDeclaration => Object::Style(element),
            Interface::DomStringMap => Object::Dataset(element),
            Interface::DomTokenList => Object::TokenList(element),
            Interface::NamedNodeMap => Object::Attributes(element),
            other => panic!("{:?} does not hang off an element", other.name()),
        };
        let key = self.insert(object);
        self.facets.insert((interface, element), key);
        key
    }

    /// The object made for the collection `object` describes: the same
    /// one every time, for an attribute marked `[SameObject]`.
    pub fn collection(&mut self, object: Object) -> NodeKey {
        let identity = (object.interface(), object.listing().expect("a collection"));
        if let Some(key) = self.collections.get(&identity) {
            return *key;
        }
        let key = self.insert(object);
        self.collections.insert(identity, key);
        key
    }

    /// What the collection at `key` lists.
    pub fn listing(&self, key: NodeKey) -> Option<Collection> {
        self.get(key)?.listing()
    }

    /// A list of these rectangles, each made an object of its own.
    pub fn rect_list(&mut self, rects: Vec<Rect>) -> NodeKey {
        let rects: Vec<NodeKey> = rects
            .into_iter()
            .map(|rect| self.insert(Object::Rect(rect)))
            .collect();
        self.insert(Object::Rects(rects))
    }

    /// The `Attr` of the element's attribute called `qualified`: the
    /// object there already is for it, or `data` kept under a new one.
    pub fn attribute(&mut self, element: NodeKey, qualified: &str, data: AttrData) -> NodeKey {
        if let Some(key) = self.attrs.get(&(element, qualified.to_owned())) {
            return *key;
        }
        let key = self.insert(Object::Attr(data));
        self.attrs.insert((element, qualified.to_owned()), key);
        key
    }

    /// The rectangle at `key`.
    pub fn rect(&self, key: NodeKey) -> Option<&Rect> {
        match self.get(key)? {
            Object::Rect(rect) => Some(rect),
            _ => None,
        }
    }

    /// The rectangle at `key`, to change.
    pub fn rect_mut(&mut self, key: NodeKey) -> Option<&mut Rect> {
        match self.get_mut(key)? {
            Object::Rect(rect) => Some(rect),
            _ => None,
        }
    }

    /// The rectangles the list at `key` holds.
    pub fn rects(&self, key: NodeKey) -> Option<&[NodeKey]> {
        match self.get(key)? {
            Object::Rects(rects) => Some(rects),
            _ => None,
        }
    }

    /// The `Attr` at `key`, to read.
    pub fn attr(&self, key: NodeKey) -> Option<&AttrData> {
        match self.get(key)? {
            Object::Attr(data) => Some(data),
            _ => None,
        }
    }

    /// The `Attr` at `key`, to change.
    pub fn attr_mut(&mut self, key: NodeKey) -> Option<&mut AttrData> {
        match self.get_mut(key)? {
            Object::Attr(data) => Some(data),
            _ => None,
        }
    }

    /// Note that the `Attr` at `key` is on `element` under the qualified
    /// name it has.
    pub fn attach(&mut self, key: NodeKey, element: NodeKey) {
        let qualified = match self.attr(key) {
            Some(data) => data.qualified(),
            None => return,
        };
        if let Some(old) = self.attrs.insert((element, qualified), key)
            && old != key
            && let Some(previous) = self.attr_mut(old)
        {
            previous.element = None;
        }
        if let Some(data) = self.attr_mut(key) {
            data.element = Some(element);
        }
    }

    /// Note that the `Attr` at `key` is on no element, keeping `value` as
    /// what it last read.
    pub fn detach(&mut self, key: NodeKey, value: &str) {
        let Some(held) = self
            .attr(key)
            .filter(|data| data.element.is_some())
            .map(|data| (data.element.expect("just checked"), data.qualified()))
        else {
            if let Some(data) = self.attr_mut(key) {
                data.value = value.to_owned();
            }
            return;
        };
        let (element, qualified) = held;
        if self.attrs.get(&(element, qualified.clone())) == Some(&key) {
            self.attrs.remove(&(element, qualified));
        }
        if let Some(data) = self.attr_mut(key) {
            data.element = None;
            data.value = value.to_owned();
        }
    }
}
