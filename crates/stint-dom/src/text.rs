//! The text of a document as a reader sees it: what layout would show, as
//! far as that can be told without laying anything out.
//!
//! Scripts, styles and templates are left out, and so is what `display: none`
//! or `visibility: hidden` hides. Block-level elements each start a new line, and
//! runs of whitespace fold into one space, as `white-space: normal` does.
//! Elements that keep their whitespace, `pre` above all, come out as they
//! were written.

use crate::style::Styles;
use crate::{Document, NodeKey, NodeKind, Step};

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

/// The text below `root`, or of the whole document, one line per block and
/// a blank one around each paragraph.
///
/// Of the page's styles it reads the inline ones alone, which keeps it cheap
/// enough for `innerText`. [`to_visible_text`] goes by all of them.
pub fn to_text(document: &Document, root: Option<NodeKey>) -> String {
    let root = root.unwrap_or_else(|| document.document_node());
    lines(document, root, &Styles::default(), true)
}

/// The text a visitor sees of the document, one line per block: what
/// [`to_text`] gives, without what these styles hide.
pub fn to_visible_text(document: &Document, styles: &Styles) -> String {
    lines(document, document.document_node(), styles, false)
}

fn lines(document: &Document, root: NodeKey, styles: &Styles, spread: bool) -> String {
    // `visibility` is inherited from what is above the root as well.
    let above = std::iter::successors(document.parent(root), |key| document.parent(*key))
        .find_map(|key| styles.shown(document, key).visible);
    let mut out = Lines {
        lines: Vec::new(),
        line: String::new(),
        space: false,
        spread,
        blank: false,
        styles,
        visible: vec![above.unwrap_or(true)],
    };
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

struct Lines<'a> {
    lines: Vec<String>,
    line: String,
    /// A space is due before the next character, unless the line ends first.
    space: bool,
    /// Whether a paragraph has a blank line around it, as `innerText` puts
    /// for its margins.
    spread: bool,
    /// A blank line is due before the next line.
    blank: bool,
    styles: &'a Styles,
    /// Whether each element still open shows its text, innermost last,
    /// after what the root inherits.
    visible: Vec<bool>,
}

impl Lines<'_> {
    fn walk(&mut self, document: &Document, root: NodeKey) {
        document.visit(root, |step| match step {
            Step::Enter(key) => self.enter(document, key),
            Step::Leave(key) => {
                self.leave(document, key);
                true
            }
        });
    }

    /// Whether the text being read now is shown.
    fn showing(&self) -> bool {
        self.visible.last().copied().unwrap_or(true)
    }

    /// The text of an element that keeps its whitespace, without what is
    /// hidden in it.
    fn preformatted(&self, document: &Document, root: NodeKey, visible: bool) -> String {
        let mut text = String::new();
        let mut open = vec![visible];
        document.visit(root, |step| match step {
            Step::Enter(key) if key == root => true,
            Step::Enter(key) => {
                let showing = open.last().copied().unwrap_or(true);
                if document.kind(key) == Some(NodeKind::Element) {
                    let shown = self.styles.shown(document, key);
                    if shown.removed {
                        return false;
                    }
                    open.push(shown.visible.unwrap_or(showing));
                } else if showing && document.is_text(key) {
                    text.push_str(document.data(key).unwrap_or_default());
                }
                true
            }
            Step::Leave(key) => {
                if document.kind(key) == Some(NodeKind::Element) {
                    open.pop();
                }
                true
            }
        });
        text
    }

    /// End what the text of an element ends.
    fn leave(&mut self, document: &Document, key: NodeKey) {
        if document.kind(key) == Some(NodeKind::Element) {
            self.visible.pop();
        }
        let name = document.local_name(key).map_or("", |name| &**name);
        if BLOCKS.contains(&name) {
            self.end_line();
            self.blank |= self.spread && name == "p";
        } else if CELLS.contains(&name) && !self.line.is_empty() {
            self.line.push('\t');
        }
    }

    /// Take a node's own part of the text. Whether its children have one.
    fn enter(&mut self, document: &Document, key: NodeKey) -> bool {
        match document.kind(key) {
            Some(NodeKind::Document) | Some(NodeKind::Fragment) => {}
            Some(NodeKind::Element) => {
                let name = document.local_name(key).map_or("", |name| &**name);
                let shown = name == "iframe"
                    && document
                        .children(key)
                        .any(|child| document.element(child).is_some());
                if HIDDEN.contains(&name) && !shown {
                    return false;
                }
                let styled = self.styles.shown(document, key);
                if styled.removed {
                    return false;
                }
                let visible = styled.visible.unwrap_or_else(|| self.showing());
                if PREFORMATTED.contains(&name) {
                    self.end_line();
                    // A newline right after the start tag or right before
                    // the end tag is not shown.
                    let text = self.preformatted(document, key, visible);
                    let text = text.strip_prefix('\n').unwrap_or(&text);
                    let text = text.strip_suffix('\n').unwrap_or(text);
                    if !text.is_empty() {
                        self.push(text.to_owned());
                    }
                    return false;
                }
                if name == "br" {
                    self.end_line();
                    return false;
                }
                if BLOCKS.contains(&name) {
                    self.end_line();
                    self.blank |= self.spread && name == "p";
                }
                // A hidden element still takes its place in the layout, so
                // its blocks keep their lines; only its text is left out.
                self.visible.push(visible);
            }
            Some(NodeKind::Text) => {
                if !self.showing() {
                    return true;
                }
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
            self.push(line);
        }
        self.line.clear();
    }

    /// Take a line, after the blank one that is due.
    fn push(&mut self, line: String) {
        if std::mem::take(&mut self.blank) && !self.lines.is_empty() {
            self.lines.push(String::new());
        }
        self.lines.push(line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_html;

    fn text(html: &str) -> String {
        let document = parse_html(html.as_bytes()).document;
        to_visible_text(&document, &Styles::in_document(&document, (1280, 720)))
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
    fn stylesheet_display_none_hides_text() {
        assert_eq!(
            text(
                "<html><head><style>.gone { display: none } \
                 @media (min-width: 1000px) { #wide { display: none } } \
                 @media print { #printed { display: none } }</style></head>\
                 <body><p class=gone>gone</p><p id=wide>wide</p>\
                 <p id=printed>printed</p><p>shown</p></body></html>"
            ),
            "printed\nshown\n"
        );
    }

    #[test]
    fn the_winning_declaration_decides_display() {
        assert_eq!(
            text(
                "<html><head><style>p { display: none } #a { display: block } \
                 .b { display: none !important }</style></head>\
                 <body><p id=a>kept by specificity</p><p class=b style='display: block'>\
                 gone by importance</p><p style='display: block'>inline wins</p></body></html>"
            ),
            "kept by specificity\ninline wins\n"
        );
    }

    #[test]
    fn visibility_hidden_hides_text_unless_a_child_shows_it() {
        assert_eq!(
            text(
                "<div style='visibility: hidden'>secret<span style='visibility: visible'>\
                 shown inside</span> and hidden again</div><div>after</div>"
            ),
            "shown inside\nafter\n"
        );
    }

    #[test]
    fn text_is_kept_where_a_rule_may_not_apply() {
        assert_eq!(
            text(
                "<style>@supports not (display: grid) { .a { display: none } }\
                 @media not (unknown-thing: 1) { .b { display: none } }\
                 .c:hover, .d::before { display: none }\
                 @layer late { .e { display: none } } .e { display: block }\
                 .f { display: none } .f { display: block }\
                 .g { display: none; display: block }</style>\
                 <style type='text/x-other'>.h { display: none }</style>\
                 <style media=print>.h { display: none }</style>\
                 <template><style>.h { display: none }</style></template>\
                 <p class=a>a<p class=b>b<p class=c>c<p class=d>d<p class=e>e\
                 <p class=f>f<p class=g>g<p class=h>h"
            ),
            "a\nb\nc\nd\ne\nf\ng\nh\n"
        );
    }

    #[test]
    fn rules_are_found_however_they_are_written() {
        assert_eq!(
            text(
                "<style>/* } */ @import 'x.css'; @layer base, over;\
                 @layer over { .a { display: none } } @layer base { p.a { display: block } }\
                 .out { color: red; .b { display: none; color: red } &.c { display: none } }\
                 .md\\:d { display: none; display: bogus }\
                 [data-x='},{'], #e { display: none }\
                 .f { @media (width >= 600px) { display: none } }\
                 @supports (display: grid) { div > .g { display: none } }</style>\
                 <p class=a>a<div class=out>out<p class=b>b</div><p class='out c'>c\
                 <p class='md:d'>d<p data-x='},{'>x<p id=e>e<p class=f>f\
                 <div><p class=g>g</div><p>end"
            ),
            "out\nend\n"
        );
    }

    #[test]
    fn preformatted_text_leaves_out_what_is_hidden_in_it() {
        assert_eq!(
            text(
                "<pre>a <i style='display: none'>gone</i>  b</pre>\
                 <pre style='visibility: hidden'>gone<b style='visibility: visible'>c</b></pre>"
            ),
            "a   b\nc\n"
        );
    }

    #[test]
    fn plain_text_goes_by_inline_styles_alone() {
        let document = parse_html(
            b"<style>.a { display: none }</style><p class=a>sheet</p><p style='display:none'>inline</p>",
        )
        .document;
        assert_eq!(to_text(&document, None), "sheet\n");
    }

    #[test]
    fn a_subtree_inherits_visibility_from_its_ancestors() {
        let document = parse_html(
            b"<div style='visibility: hidden'><p id='x'>hidden</p><p>still hidden</p></div>",
        )
        .document;
        let root = document.element_by_id("x").expect("the paragraph");
        assert_eq!(to_text(&document, Some(root)), "");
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
