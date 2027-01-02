//! What a load hands back.

use std::fmt;
use std::time::Duration;

use stint_dom::{Document, Styles, to_html, to_visible_text};
use stint_webapi::ConsoleEntry;

/// How a load ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadState {
    /// The document arrived whole and its load event fired.
    Loaded,
    /// The document was cut short: the network ran out of time or bytes.
    /// What arrived was parsed.
    Truncated,
    /// Scripts were stopped: the load spent its script budget. The rest of
    /// the document was parsed without running anything.
    ScriptLimit,
    /// The load event fired, but a script of the page failed, and the page
    /// shows next to nothing: of the text the server sent, if it sent any,
    /// most is gone.
    ScriptError,
    /// Nothing came back that could be shown.
    Failed,
}

/// How long the stages of a load took, each from its start.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Timings {
    /// Until the response headers arrived.
    pub response: Option<Duration>,
    /// Until `DOMContentLoaded`.
    pub interactive: Option<Duration>,
    /// Until `load`.
    pub load: Option<Duration>,
}

/// The document a load left behind, and what happened on the way.
pub struct LoadOutcome {
    /// The document's final address, after any redirects.
    pub url: String,
    /// The response's status code.
    pub status: Option<u16>,
    /// The response's MIME type, without parameters.
    pub mime: Option<String>,
    /// How many bytes of the document were read.
    pub bytes: usize,
    /// How the load ended.
    pub state: LoadState,
    /// What went wrong, when something did.
    pub error: Option<String>,
    /// The document as its scripts left it.
    pub document: Document,
    /// What the page said through `console`, and the errors it raised.
    pub console: Vec<ConsoleEntry>,
    pub timings: Timings,
    /// How many scripts ran.
    pub scripts: usize,
    /// How many errors and rejected promises of the page nothing caught.
    pub script_errors: usize,
    pub api_calls: Vec<crate::resources::ApiCall>,
    pub challenge: bool,
    /// How many timer callbacks ran.
    pub timers: usize,
    /// How many timers were still pending when the load ended, across
    /// every frame. Each one may still run and change the page.
    pub pending_timers: usize,
    /// The addresses of the frames the page showed, in the order they were
    /// attached, when it showed any.
    pub frames: Vec<String>,
    /// Why what [`Options::wait_for`](crate::Options::wait_for) says never
    /// became true.
    pub unmet: Option<String>,
    pub(crate) styles: Styles,
}

impl LoadOutcome {
    /// A load that has nothing to show.
    pub(crate) fn failed(url: &str, error: impl Into<String>) -> Self {
        Self {
            url: url.to_owned(),
            status: None,
            mime: None,
            bytes: 0,
            state: LoadState::Failed,
            error: Some(error.into()),
            document: Document::new(),
            console: Vec::new(),
            timings: Timings::default(),
            scripts: 0,
            script_errors: 0,
            api_calls: Vec::new(),
            challenge: false,
            timers: 0,
            pending_timers: 0,
            frames: Vec::new(),
            unmet: None,
            styles: Styles::default(),
        }
    }

    /// The document serialized as HTML.
    pub fn html(&self) -> String {
        to_html(&self.document, None)
    }

    /// The document's text, one line per block, without what the
    /// page's styles hide, as far as `Options::stylesheets` had them read.
    pub fn text(&self) -> String {
        to_visible_text(&self.document, &self.styles)
    }

    /// What is wrong with a page whose scripts failed, when that left it
    /// without text. `sent` is the text the server sent, for an address.
    ///
    /// Most pages that raise an error are none the worse for it, and some
    /// show less than they were sent, as what they hide until it is asked
    /// for. So this is for what shows nothing, or a small part of it.
    pub(crate) fn wiped(&self, sent: impl FnOnce(&str) -> Option<String>) -> Option<String> {
        let first = self
            .console
            .iter()
            .find(|entry| entry.level == stint_webapi::Level::Uncaught)?;
        let shown = letters(&self.text());
        // No page that shows this much has lost its text.
        if shown > 5000 {
            return None;
        }
        let sent = sent(&self.url).map_or(0, |text| letters(&text));
        let what = match (shown, sent) {
            (0, 0) => "the page shows no text",
            (0, _) => "the text the server sent is gone",
            _ if shown * 4 < sent => "most of the text the server sent is gone",
            _ => return None,
        };
        let why = first.text.lines().next().unwrap_or_default();
        Some(format!("A script of the page failed, and {what}: {why}"))
    }

    /// What the page reported as an error: console errors and scripts
    /// that threw.
    pub fn errors(&self) -> impl Iterator<Item = &ConsoleEntry> {
        self.console.iter().filter(|entry| {
            matches!(
                entry.level,
                stint_webapi::Level::Error | stint_webapi::Level::Uncaught
            )
        })
    }
}

/// How many characters of a text are not whitespace.
fn letters(text: &str) -> usize {
    text.chars().filter(|c| !c.is_whitespace()).count()
}

impl fmt::Debug for LoadOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoadOutcome")
            .field("url", &self.url)
            .field("status", &self.status)
            .field("mime", &self.mime)
            .field("bytes", &self.bytes)
            .field("state", &self.state)
            .field("error", &self.error)
            .field("nodes", &self.document.node_count())
            .field("console", &self.console)
            .field("timings", &self.timings)
            .field("scripts", &self.scripts)
            .field("timers", &self.timers)
            .field("pending_timers", &self.pending_timers)
            .field("frames", &self.frames)
            .finish()
    }
}
