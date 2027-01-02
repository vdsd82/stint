//! The text of a document as a reader sees it: what layout would show, as
//! far as that can be told without laying anything out.
//!
//! Scripts, styles and templates are left out, and so is what `display: none`
//! or `visibility: hidden` hides. Block-level elements each start a new line,
//! and so do those a style makes one and the items of a flex or grid
//! container. Runs of whitespace fold into one space, as `white-space:
//! normal` does.
//! Elements that keep their whitespace, `pre` above all, come out as they
//! were written.

use crate::style::{Flow, Styles};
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

/// Whether an element takes lines of its own whatever its style.
pub(crate) fn is_block(document: &Document, key: NodeKey) -> bool {
    document
        .local_name(key)
        .is_some_and(|name| BLOCKS.contains(&&**name))
}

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
        open: vec![Open {
            visible: above.unwrap_or(true),
            flow: Flow::Inline,
            inside: Flow::Inline,
        }],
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
    /// The elements still open, innermost last, after what the root is in.
    open: Vec<Open>,
}

/// An element whose text is being read.
#[derive(Clone, Copy)]
struct Open {
    /// Whether it shows its text.
    visible: bool,
    /// How it stands to what is around it, and how what is in it does.
    flow: Flow,
    inside: Flow,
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
        self.open.last().is_none_or(|open| open.visible)
    }

    /// The text of an element that keeps its whitespace, without what is
    /// hidden in it.
    fn preformatted(&self, document: &Document, root: NodeKey, visible: bool) -> String {
        let mut text = String::new();
        // A line that a style ends, unless a newline does.
        let mut due = false;
        let mut open = vec![Open {
            visible,
            flow: Flow::Inline,
            inside: self.styles.shown(document, root).inside(Flow::Inline),
        }];
        document.visit(root, |step| match step {
            Step::Enter(key) if key == root => true,
            Step::Enter(key) => {
                let around = *open.last().expect("the root is open");
                if document.kind(key) == Some(NodeKind::Element) {
                    if document.is_html_element(key, "br") {
                        text.push('\n');
                        due = false;
                        return false;
                    }
                    let shown = self.styles.shown(document, key);
                    if shown.removed {
                        return false;
                    }
                    let flow = shown.flow(around.inside);
                    due |= flow == Flow::Lined;
                    open.push(Open {
                        visible: shown.visible.unwrap_or(around.visible),
                        flow,
                        inside: shown.inside(around.inside),
                    });
                } else if around.visible && document.is_text(key) {
                    let data = document.data(key).unwrap_or_default();
                    if data.is_empty() {
                        return true;
                    }
                    if std::mem::take(&mut due)
                        && !text.is_empty()
                        && !text.ends_with('\n')
                        && !data.starts_with('\n')
                    {
                        text.push('\n');
                    }
                    text.push_str(data);
                }
                true
            }
            Step::Leave(key) => {
                if document.kind(key) == Some(NodeKind::Element)
                    && let Some(left) = open.pop()
                {
                    due |= left.flow == Flow::Lined;
                }
                true
            }
        });
        text
    }

    /// End what the text of an element ends.
    fn leave(&mut self, document: &Document, key: NodeKey) {
        if document.kind(key) != Some(NodeKind::Element) {
            return;
        }
        let flow = self.open.pop().map_or(Flow::Inline, |open| open.flow);
        let name = document.local_name(key).map_or("", |name| &**name);
        self.part(flow);
        if flow == Flow::Lined {
            self.blank |= self.spread && name == "p";
        } else if CELLS.contains(&name) && !self.line.is_empty() {
            self.line.push('\t');
        }
    }

    /// End a line, or a word, where an element that stands so starts or ends.
    fn part(&mut self, flow: Flow) {
        match flow {
            Flow::Inline => {}
            Flow::Spaced => self.space |= !self.line.is_empty() && !self.line.ends_with('\t'),
            Flow::Lined => self.end_line(),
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
                let around = self.open.last().map_or(Flow::Inline, |open| open.inside);
                let flow = if BLOCKS.contains(&name) {
                    Flow::Lined
                } else {
                    styled.flow(around)
                };
                self.part(flow);
                self.blank |= self.spread && name == "p";
                // A hidden element still takes its place in the layout, so
                // its blocks keep their lines; only its text is left out.
                self.open.push(Open {
                    visible,
                    flow,
                    inside: styled.inside(around),
                });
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
    fn what_a_style_sets_apart_does_not_run_together() {
        assert_eq!(
            text(
                "<style>nav { display: flex } .grid { display: grid } .block { display: block }\
                 .badge { display: inline-flex } .pass { display: contents }</style>\
                 <nav><a>Docs</a><a>Tutorial</a><span class=pass><a>Blog</a><a>News</a></span></nav>\
                 <span>before<span class=grid><b>one</b><b>two <i>and</i> more</b></span>after</span>\
                 <p>a <span class=badge><i>new</i><b>thing</b></span> here</p>\
                 <span class=block>x</span><span class=block>y</span>"
            ),
            "Docs\nTutorial\nBlog\nNews\nbefore\none\ntwo and more\nafter\n\
             a new thing here\nx\ny\n"
        );
    }

    #[test]
    fn what_a_style_sets_apart_is_listed_by_its_place() {
        let document = parse_html(
            b"<body><nav style='display:flex'><a>1</a><div>2</div></nav><b style='display:inline-grid'><i>3</i></b><b style='display:block'>4</b>",
        )
        .document;
        let hidden = crate::hidden_elements(&document, &Styles::default());
        // html, head, body, nav, a, div, b, i, b
        assert_eq!(hidden.lined, [4, 8]);
        assert_eq!(hidden.spaced, [7]);
        assert!(hidden.removed.is_empty() && hidden.invisible.is_empty());
    }

    #[test]
    fn preformatted_lines_end_where_a_style_or_a_break_ends_them() {
        assert_eq!(
            text(
                "<style>.l { display: block } .g { display: grid }</style>\
                 <pre><span class=l>a  b</span><span class=l>c</span></pre>\
                 <pre><code class=g><span>d</span>\n<span>e</span><span>f</span></code></pre>\
                 <pre><span>g<br></span><span>h<br></span></pre>"
            ),
            "a  b\nc\nd\ne\nf\ng\nh\n"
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
