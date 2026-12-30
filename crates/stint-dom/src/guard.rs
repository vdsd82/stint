//! A limit on how deep a page's markup nests.
//!
//! The tree construction rules look through all the open elements for many
//! tags, so markup that only ever opens elements takes time by the square
//! of its length. Browsers stop nesting at some depth and put what would be
//! deeper side by side. So does this, between the tokenizer and the tree
//! builder: an element opened too deep is closed again right away.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};

use html5ever::buffer_queue::BufferQueue;
use html5ever::tendril::fmt::UTF8;
use html5ever::tendril::{StrTendril, TendrilSink};
use html5ever::tokenizer::{
    Tag, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts,
};
use html5ever::tree_builder::{TreeBuilder, TreeSink, create_element};
use html5ever::{LocalName, QualName, TokenizerResult};

use crate::arena::NodeKey;
use crate::builder::{HtmlBuilder, ParsedDocument};

/// How deep elements nest, as in Chrome.
pub(crate) const MAX_DEPTH: usize = 512;

/// How many of the elements closed early an end tag is compared with.
const REACH: usize = 32;

/// Elements that hold no elements: void ones, and those whose content the
/// tokenizer reads as text, which it must be told of the usual way.
const LEAVES: &[&str] = &[
    "area",
    "base",
    "basefont",
    "bgsound",
    "br",
    "col",
    "embed",
    "frame",
    "hr",
    "iframe",
    "img",
    "input",
    "keygen",
    "link",
    "meta",
    "noembed",
    "noframes",
    "noscript",
    "param",
    "plaintext",
    "script",
    "source",
    "style",
    "textarea",
    "title",
    "track",
    "wbr",
    "xmp",
];

struct DepthGuard {
    tree: TreeBuilder<NodeKey, HtmlBuilder>,
    /// Start tags without their end tag, which is at least the depth. Many
    /// end tags may be left out, so this only says when to look.
    open: Cell<usize>,
    /// Elements that were closed early, whose end tags are still to come.
    closed: RefCell<Vec<LocalName>>,
}

impl DepthGuard {
    /// Whether an end tag is that of an element that was closed early.
    fn already_closed(&self, name: &LocalName) -> bool {
        let mut closed = self.closed.borrow_mut();
        let from = closed.len().saturating_sub(REACH);
        let Some(at) = closed[from..].iter().rposition(|other| other == name) else {
            return false;
        };
        closed.truncate(from + at);
        true
    }

    /// Count a start tag. Whether its element would be too deep.
    fn too_deep(&self, tag: &Tag) -> bool {
        let open = self.open.get() + 1;
        if open > MAX_DEPTH {
            let depth = self.tree.sink.depth();
            if depth >= MAX_DEPTH {
                return true;
            }
            self.open.set(depth + 1);
        } else if !tag.self_closing {
            self.open.set(open);
        }
        false
    }
}

impl TokenSink for DepthGuard {
    type Handle = NodeKey;

    fn process_token(&self, token: Token, line: u64) -> TokenSinkResult<NodeKey> {
        if let Token::TagToken(tag) = &token {
            match tag.kind {
                _ if LEAVES.contains(&&*tag.name) => {}
                TagKind::StartTag => {
                    if self.too_deep(tag) {
                        let end = Tag {
                            kind: TagKind::EndTag,
                            name: tag.name.clone(),
                            self_closing: false,
                            attrs: Vec::new(),
                            had_duplicate_attributes: false,
                        };
                        if !tag.self_closing {
                            self.closed.borrow_mut().push(tag.name.clone());
                        }
                        let result = self.tree.process_token(token, line);
                        let _ = self.tree.process_token(Token::TagToken(end), line);
                        return result;
                    }
                }
                TagKind::EndTag => {
                    if self.already_closed(&tag.name) {
                        return TokenSinkResult::Continue;
                    }
                    self.open.set(self.open.get().saturating_sub(1));
                }
            }
        }
        self.tree.process_token(token, line)
    }

    fn end(&self) {
        self.tree.end();
    }

    fn adjusted_current_node_present_but_not_in_html_namespace(&self) -> bool {
        self.tree
            .adjusted_current_node_present_but_not_in_html_namespace()
    }
}

/// html5ever's parser with the guard in it.
pub(crate) struct GuardedParser {
    tokenizer: Tokenizer<DepthGuard>,
    input: BufferQueue,
}

impl GuardedParser {
    fn new(tree: TreeBuilder<NodeKey, HtmlBuilder>, options: TokenizerOpts) -> Self {
        let guard = DepthGuard {
            tree,
            open: Cell::new(0),
            closed: RefCell::new(Vec::new()),
        };
        Self {
            tokenizer: Tokenizer::new(guard, options),
            input: BufferQueue::default(),
        }
    }

    pub(crate) fn document(builder: HtmlBuilder) -> Self {
        Self::new(
            TreeBuilder::new(builder, Default::default()),
            Default::default(),
        )
    }

    /// Parse as the content of an element called `name`.
    pub(crate) fn fragment(builder: HtmlBuilder, name: QualName) -> Self {
        let context = create_element(&builder, name, Vec::new());
        let tree = TreeBuilder::new_for_fragment(builder, context, None, Default::default());
        let options = TokenizerOpts {
            initial_state: Some(tree.tokenizer_state_for_context_elem(true)),
            ..Default::default()
        };
        Self::new(tree, options)
    }

    pub(crate) fn builder(&self) -> &HtmlBuilder {
        &self.tokenizer.sink.tree.sink
    }

    /// Take all the input there is. The tokenizer stops at each script,
    /// which the loader deals with by what it feeds.
    fn run(&self) {
        while !matches!(self.tokenizer.feed(&self.input), TokenizerResult::Done) {}
    }
}

impl TendrilSink<UTF8> for GuardedParser {
    type Output = ParsedDocument;

    fn process(&mut self, text: StrTendril) {
        self.input.push_back(text);
        self.run();
    }

    fn error(&mut self, what: Cow<'static, str>) {
        self.builder().parse_error(what);
    }

    fn finish(self) -> ParsedDocument {
        self.run();
        self.tokenizer.end();
        self.tokenizer.sink.tree.sink.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::MAX_DEPTH;
    use crate::builder::{fragment, parse_html};
    use crate::{Document, SelectorList, html_name, import_subtree, to_html, to_text};

    fn deepest(document: &Document) -> usize {
        document
            .subtree(document.document_node())
            .map(|node| document.ancestors(node).count())
            .max()
            .unwrap_or(0)
    }

    fn count(document: &Document, selector: &str) -> usize {
        SelectorList::parse(selector)
            .unwrap()
            .select_all(document, document.document_node())
            .len()
    }

    #[test]
    fn deep_markup_is_flattened_and_nothing_of_it_is_lost() {
        let many = 20_000;
        let html = format!(
            "{}<i>in</i>{}<p id=after>out",
            "<div>".repeat(many),
            "</div>".repeat(many)
        );
        let document = parse_html(html.as_bytes()).document;
        assert!(
            deepest(&document) <= MAX_DEPTH + 3,
            "{}",
            deepest(&document)
        );
        assert_eq!(count(&document, "div"), many);
        assert_eq!(count(&document, "body > #after"), 1);
        assert_eq!(to_text(&document, None), "in\n\nout\n");
        let inner = fragment(html_name("div"), &html);
        assert!(deepest(&inner) <= MAX_DEPTH + 3);
        assert_eq!(count(&inner, "div"), many);
    }

    #[test]
    fn nested_templates_count_too() {
        let started = std::time::Instant::now();
        parse_html("<template>".repeat(50_000).as_bytes());
        assert!(started.elapsed().as_secs() < 10);
    }

    #[test]
    fn left_out_end_tags_are_not_depth() {
        let html = format!("<ul>{}</ul><p>x", "<li><b>a</b>".repeat(5_000));
        let document = parse_html(html.as_bytes()).document;
        assert_eq!(count(&document, "ul > li > b"), 5_000);
        assert_eq!(count(&document, "body > p"), 1);
    }

    #[test]
    fn trees_scripts_nest_without_end_can_be_read_and_copied() {
        let mut document = Document::new();
        let root = document.create_element(html_name("div"));
        let mut node = root;
        for _ in 0..200_000 {
            let child = document.create_element(html_name("div"));
            document.append_child(node, child);
            node = child;
        }
        document.append_text(node, "deep");
        assert_eq!(to_text(&document, Some(root)), "deep\n");
        let html = to_html(&document, Some(root));
        assert!(html.ends_with("deep</div>") || html.contains("deep</div></div>"));
        let mut other = Document::new();
        let copy = import_subtree(&mut other, &document, root).unwrap();
        assert_eq!(to_html(&other, Some(copy)), html);
    }
}
