//! The text of a document as a reader sees it: what layout would show, as
//! far as that can be told without laying anything out.
//!
//! Scripts, styles and templates are left out, block-level elements each
//! start a new line, and runs of whitespace fold into one space, as
//! `white-space: normal` does. Elements that keep their whitespace, `pre`
//! above all, come out as they were written.

use crate::{Document, NodeKey, Step};

/// Elements that start a new line before and after them, as blocks do.
const BLOCKS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "body",
    "caption",
    "center",
    "dd",
    "details",
    "dialog",
    "dir",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hgroup",
    "hr",
    "html",
    "legend",
    "li",
    "main",
    "menu",
    "nav",
    "ol",
    "p",
    "search",
    "section",
    "summary",
    "table",
    "tbody",
    "tr",
    "ul",
];

/// Elements that end a table cell, whose text sits beside the next cell's.
const CELLS: &[&str] = &["td", "th"];

/// Elements whose text is never shown. An `iframe` is one of them, unless
/// what it showed was put inside it, as a page with its frames shown is
/// handed back: then that is its text, where the page shows it.
const HIDDEN: &[&str] = &[
    "base", "canvas", "datalist", "embed", "head", "iframe", "img", "input", "link", "meta",
    "noscript", "object", "script", "style", "template",
];

/// Elements that keep their whitespace, as `white-space: pre` does.
const PREFORMATTED: &[&str] = &["listing", "plaintext", "pre"];

/// The text below `root`, or of the whole document, one line per block.
pub fn to_text(document: &Document, root: Option<NodeKey>) -> String {
    let root = root.unwrap_or_else(|| document.document_node());
    let mut out = Lines::default();
    out.walk(document, root);
    out.end_line();
    if out.lines.is_empty() {
        String::new()
    } else {
        let mut text = out.lines.join("\n");
        text.push('\n');
        text
    }
}

/// Whether an element takes no part in layout.
fn is_hidden(document: &Document, key: NodeKey) -> bool {
    if document.has_attribute(key, "hidden") {
        return true;
    }
    let Some(style) = document.attribute(key, "style") else {
        return false;
    };
    let style = style.to_ascii_lowercase();
    style.split([';', '{']).any(|declaration| {
        declaration
            .split_once(':')
            .is_some_and(|(name, value)| name.trim() == "display" && value.trim() == "none")
    })
}

#[derive(Default)]
struct Lines {
    lines: Vec<String>,
    line: String,
    /// A space is due before the next character, unless the line ends first.
    space: bool,
}

impl Lines {
    fn walk(&mut self, document: &Document, root: NodeKey) {
        document.visit(root, |step| match step {
            Step::Enter(key) => self.enter(document, key),
            Step::Leave(key) => {
                self.leave(document, key);
                true
            }
        });
    }

    /// End what the text of an element ends.
    fn leave(&mut self, document: &Document, key: NodeKey) {
        let name = document.local_name(key).map_or("", |name| &**name);
        if BLOCKS.contains(&name) {
            self.end_line();
        } else if CELLS.contains(&name) && !self.line.is_empty() {
            self.line.push('\t');
        }
    }

    /// Take a node's own part of the text. Whether its children have one.
    fn enter(&mut self, document: &Document, key: NodeKey) -> bool {
        use crate::NodeKind;
        match document.kind(key) {
            Some(NodeKind::Document) | Some(NodeKind::Fragment) => {}
            Some(NodeKind::Element) => {
                let name = document.local_name(key).map_or("", |name| &**name);
                let shown = name == "iframe"
                    && document
                        .children(key)
                        .any(|child| document.element(child).is_some());
                if (HIDDEN.contains(&name) && !shown) || is_hidden(document, key) {
                    return false;
                }
                if PREFORMATTED.contains(&name) {
                    self.end_line();
                    // A newline right after the start tag or right before
                    // the end tag is not shown.
                    let text = document.text_content(key);
                    let text = text.strip_prefix('\n').unwrap_or(&text);
                    let text = text.strip_suffix('\n').unwrap_or(text);
                    if !text.is_empty() {
                        self.lines.push(text.to_owned());
                    }
                    return false;
                }
                if name == "br" {
                    self.end_line();
                    return false;
                }
                if BLOCKS.contains(&name) {
                    self.end_line();
                }
            }
            Some(NodeKind::Text) => {
                for letter in document.data(key).unwrap_or_default().chars() {
                    if letter.is_whitespace() {
                        // Whitespace at the start of a line is not shown.
                        self.space |= !self.line.is_empty() && !self.line.ends_with('\t');
                    } else {
                        if self.space {
                            self.line.push(' ');
                            self.space = false;
                        }
                        self.line.push(letter);
                    }
                }
            }
            _ => {}
        }
        true
    }

    /// End the current line, dropping what only matters in the middle of one.
    fn end_line(&mut self) {
        self.space = false;
        let line = self.line.trim_end().to_owned();
        if !line.is_empty() {
            self.lines.push(line);
        }
        self.line.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_html;

    fn text(html: &str) -> String {
        let document = parse_html(html.as_bytes()).document;
        to_text(&document, None)
    }

    #[test]
    fn blocks_take_a_line_each_and_whitespace_folds() {
        assert_eq!(
            text(
                "<html><body><p>Hello,\n   <b>world</b>!</p><p>Second   paragraph</p></body></html>"
            ),
            "Hello, world!\nSecond paragraph\n"
        );
    }

    #[test]
    fn inline_text_stays_on_one_line_and_breaks_split_it() {
        assert_eq!(
            text("<div>one <span>two</span> three<br>four</div>"),
            "one two three\nfour\n"
        );
    }

    #[test]
    fn scripts_styles_and_hidden_elements_are_left_out() {
        assert_eq!(
            text(
                "<body><script>var x = '<p>not text</p>'</script><style>p {}</style>\
                  <template><p>template</p></template><p hidden>hidden</p>\
                  <p style='color: red; DISPLAY: none'>display none</p><p>shown</p></body>"
            ),
            "shown\n"
        );
    }

    #[test]
    fn preformatted_text_keeps_its_whitespace() {
        assert_eq!(
            text("<body><pre>\n  keep   this\n    as is\n</pre><p>after</p></body>"),
            "  keep   this\n    as is\nafter\n"
        );
    }

    #[test]
    fn table_cells_sit_beside_each_other() {
        assert_eq!(
            text(
                "<table><tr><th>Name</th><th>Value</th></tr><tr><td>a</td><td>1 000</td></tr></table>"
            ),
            "Name\tValue\na\t1 000\n"
        );
    }

    #[test]
    fn extracts_visible_text_only() {
        assert_eq!(
            text(
                "<title>Ignored</title><style>x{}</style><h1>Title</h1><p>Hello <b>world</b>.</p><script>nope()</script><div>Bye</div>"
            ),
            "Title\nHello world.\nBye\n"
        );
    }

    #[test]
    fn a_document_of_text_is_its_text() {
        let document = parse_html(b"<html><body>just words</body></html>").document;
        assert_eq!(to_text(&document, None), "just words\n");
        let empty = crate::Document::new();
        assert_eq!(to_text(&empty, None), "");
    }
}
