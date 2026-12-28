//! HTML serialization and plain-text extraction.

use crate::arena::NodeKey;
use crate::document::Document;
use crate::node::NodeKind;

/// Elements the HTML serializer never closes and never escapes text in.
const VOID: &[&str] = &[
    "area", "base", "basefont", "bgsound", "br", "col", "embed", "frame", "hr", "img", "input",
    "keygen", "link", "meta", "param", "source", "track", "wbr",
];

const RAW_TEXT: &[&str] = &[
    "style",
    "script",
    "xmp",
    "iframe",
    "noembed",
    "noframes",
    "noscript",
    "plaintext",
];

fn is_one_of(document: &Document, key: NodeKey, names: &[&str]) -> bool {
    document.element(key).is_some_and(|element| {
        &*element.name.ns == crate::document::HTML_NAMESPACE
            && names.contains(&&*element.name.local)
    })
}

fn escape_text(text: &str, out: &mut String) {
    for unit in text.chars() {
        match unit {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\u{a0}' => out.push_str("&nbsp;"),
            _ => out.push(unit),
        }
    }
}

fn escape_attribute(value: &str, out: &mut String) {
    for unit in value.chars() {
        match unit {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '\u{a0}' => out.push_str("&nbsp;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(unit),
        }
    }
}

/// Serialize a node and its descendants following the HTML serialization
/// algorithm. `root` of `None` serializes the whole document.
pub fn to_html(document: &Document, root: Option<NodeKey>) -> String {
    let root = root.unwrap_or_else(|| document.document_node());
    let mut out = String::new();
    if root == document.document_node() {
        for child in document.children(root) {
            write_node(document, child, &mut out, &mut None);
        }
    } else {
        write_node(document, root, &mut out, &mut None);
    }
    out
}

/// The whole document, with each element's place in document order in a
/// `data-stint-box` attribute, for a renderer to name elements by.
pub fn to_marked_html(document: &Document) -> String {
    let mut out = String::new();
    write_node(document, document.document_node(), &mut out, &mut Some(0));
    out
}

/// `marks` counts the elements written so far, when they are numbered.
/// A `<template>` is written with its contents between its tags.
fn write_node(document: &Document, root: NodeKey, out: &mut String, marks: &mut Option<usize>) {
    // A stack of its own, since templates may nest far deeper than ours.
    let mut todo = vec![(root, false)];
    while let Some((key, ending)) = todo.pop() {
        if ending {
            if let Some(element) = document.element(key) {
                out.push_str("</");
                push_lowercase(&element.name.local, out);
                out.push('>');
            }
        } else if open_node(document, key, out, marks) {
            todo.push((key, true));
            let from = document.template_contents(key).unwrap_or(key);
            let first = todo.len();
            todo.extend(document.children(from).map(|child| (child, false)));
            todo[first..].reverse();
        }
    }
}

fn push_lowercase(name: &str, out: &mut String) {
    let start = out.len();
    out.push_str(name);
    out[start..].make_ascii_lowercase();
}

/// Write what comes before a node's children. Whether they and an end are
/// still to come.
fn open_node(
    document: &Document,
    key: NodeKey,
    out: &mut String,
    marks: &mut Option<usize>,
) -> bool {
    match document.kind(key) {
        Some(NodeKind::Text) => {
            let raw = document
                .parent(key)
                .is_some_and(|parent| is_one_of(document, parent, RAW_TEXT));
            let data = document.data(key).unwrap_or("");
            if raw {
                out.push_str(data);
            } else {
                escape_text(data, out);
            }
        }
        Some(NodeKind::Comment) => {
            out.push_str("<!--");
            out.push_str(document.data(key).unwrap_or(""));
            out.push_str("-->");
        }
        Some(NodeKind::ProcessingInstruction) => {
            if let Some(instruction) = document.instruction(key) {
                out.push_str("<?");
                out.push_str(&instruction.target);
                out.push(' ');
                out.push_str(&instruction.data);
                out.push('>');
            }
        }
        Some(NodeKind::DocumentType) => {
            if let Some(doctype) = document.doctype(key) {
                out.push_str("<!DOCTYPE ");
                out.push_str(&doctype.name);
                if !doctype.public_id.is_empty() {
                    out.push_str(" PUBLIC \"");
                    out.push_str(&doctype.public_id);
                    out.push('"');
                }
                if !doctype.system_id.is_empty() {
                    if doctype.public_id.is_empty() {
                        out.push_str(" SYSTEM");
                    }
                    out.push_str(" \"");
                    out.push_str(&doctype.system_id);
                    out.push('"');
                }
                out.push('>');
            }
        }
        Some(NodeKind::Document | NodeKind::Fragment) => {}
        Some(NodeKind::Element) => {
            let Some(element) = document.element(key) else {
                return false;
            };
            let html = &*element.name.ns == crate::document::HTML_NAMESPACE;
            out.push('<');
            push_lowercase(&element.name.local, out);
            for attr in &element.attrs {
                out.push(' ');
                if let Some(prefix) = &attr.name.prefix {
                    out.push_str(prefix);
                    out.push(':');
                }
                out.push_str(&attr.name.local);
                out.push_str("=\"");
                escape_attribute(&attr.value, out);
                out.push('"');
            }
            if let Some(place) = marks {
                out.push_str(&format!(" data-stint-box=\"{place}\""));
                *place += 1;
            }
            // Foreign elements without children may close themselves.
            let is_void = |name: &&str| (*element.name.local).eq_ignore_ascii_case(name);
            if html && VOID.iter().any(is_void) {
                out.push('>');
                return false;
            }
            let has_children = document.first_child(key).is_some();
            if !has_children && !html {
                out.push_str(" />");
                return false;
            }
            out.push('>');
        }
        None => return false,
    }
    true
}

/// Serialize the children of a node only, as `innerHTML` does.
pub fn to_inner_html(document: &Document, root: NodeKey) -> String {
    let mut out = String::new();
    let from = document.template_contents(root).unwrap_or(root);
    for child in document.children(from) {
        write_node(document, child, &mut out, &mut None);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builder::parse_html;

    fn doc(html: &str) -> Document {
        parse_html(html.as_bytes()).document
    }

    #[test]
    fn marks_number_elements_in_document_order() {
        let document = doc("<body><p title=a>x</p><br></body>");
        assert_eq!(
            to_marked_html(&document),
            "<html data-stint-box=\"0\"><head data-stint-box=\"1\"></head><body data-stint-box=\"2\">\
             <p title=\"a\" data-stint-box=\"3\">x</p><br data-stint-box=\"4\"></body></html>"
        );
    }

    /// The serialized content of `<body>`.
    fn body_inner(document: &Document) -> String {
        let body = document
            .elements_by_tag_name(document.document_node(), "body")
            .pop()
            .expect("body");
        to_inner_html(document, body)
    }

    #[test]
    fn escapes_like_a_browser() {
        assert_eq!(
            body_inner(&doc("<p a='x\"y' b=\"&amp;\">1 &lt; 2 &amp; 3</p>")),
            "<p a=\"x&quot;y\" b=\"&amp;\">1 &lt; 2 &amp; 3</p>"
        );
    }

    #[test]
    fn keeps_raw_text_elements_raw() {
        assert_eq!(
            to_html(
                &doc("<script>if (a < b && c > d) {}</script><style>a>b{}</style>"),
                None
            ),
            "<html><head><script>if (a < b && c > d) {}</script><style>a>b{}</style></head><body></body></html>"
        );
    }

    #[test]
    fn serializes_doctype_and_comment() {
        assert_eq!(
            to_html(
                &doc(
                    "<!DOCTYPE html PUBLIC \"-//W3C//DTD HTML 4.01//EN\" \"http://www.w3.org/TR/html4/strict.dtd\"><!-- c --><br>"
                ),
                None
            ),
            "<!DOCTYPE html PUBLIC \"-//W3C//DTD HTML 4.01//EN\" \"http://www.w3.org/TR/html4/strict.dtd\"><!-- c --><html><head></head><body><br></body></html>"
        );
    }

    #[test]
    fn serializes_a_subtree() {
        let document = doc("<div id=\"a\"><p>x</p></div><p>y</p>");
        let div = document.element_by_id("a").unwrap();
        assert_eq!(
            to_html(&document, Some(div)),
            "<div id=\"a\"><p>x</p></div>"
        );
    }
}
