//! Document arena, node model, HTML tree building and serialization.
//!
//! A [`Document`] owns every node of one page. Nodes live in a generational
//! arena and are addressed by [`NodeKey`]; the kind-specific data (element
//! names and attributes, text) lives in separate typed stores so a node
//! record is 28 bytes regardless of its kind.
//!
//! ```no_run
//! let parsed = stint_dom::parse_html(b"<p>Hello <b>world</b></p>");
//! let id = parsed.document.element_by_id("missing");
//! let html = stint_dom::to_html(&parsed.document, None);
//! ```

pub mod arena;
pub mod builder;
mod computed;
pub mod copy;
pub mod document;
mod guard;
pub mod node;
pub mod query;
pub mod script_boundary;
pub mod serialize;
mod style;
pub mod text;

pub use arena::{Arena, NULL, NodeKey};
pub use builder::{HtmlBuilder, HtmlParser, ParsedDocument, parse_html};
pub use computed::{
    Computed, Read as ReadStyles, Setting, color as css_color, names as style_names,
};
pub use copy::{import_subtree, import_subtree_as};
pub use document::{
    AttributeChange, Doctype, Document, ElementData, HTML_NAMESPACE, MATHML_NAMESPACE, Mark,
    ProcessingInstruction, SVG_NAMESPACE, Step, attribute_name, html_name,
};
pub use node::{Node, NodeKind};
pub use query::SelectorList;
pub use script_boundary::split as split_at_script_end;
pub use serialize::{to_html, to_inner_html, to_marked_html};
pub use style::{External, Hidden, Sources, Styles, hidden_elements};
pub use text::{to_text, to_visible_text};

/// The crate version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
