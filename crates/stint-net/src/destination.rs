//! What a request is for. Browsers say it with `Sec-Fetch-*` headers and
//! choose an `Accept` by it, and so do we.

use std::fmt;

/// The kind of resource a request will be used as.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Destination {
    /// A page navigation.
    Document,
    /// A document in a frame.
    Iframe,
    Script,
    Style,
    Image,
    Font,
    /// `XMLHttpRequest`.
    Xhr,
    /// The `fetch` API.
    Fetch,
    /// Anything without a more specific destination.
    Other,
}

impl Destination {
    /// The `Sec-Fetch-Dest` value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Document => "document",
            Self::Iframe => "iframe",
            Self::Script => "script",
            Self::Style => "style",
            Self::Image => "image",
            Self::Font => "font",
            Self::Xhr | Self::Fetch | Self::Other => "empty",
        }
    }

    /// The `Sec-Fetch-Mode` value.
    pub fn mode(self) -> &'static str {
        match self {
            Self::Document => "navigate",
            Self::Xhr | Self::Fetch | Self::Font => "cors",
            Self::Iframe | Self::Script | Self::Style | Self::Image | Self::Other => "no-cors",
        }
    }

    /// The `Accept` for this destination, where the identity leaves it to us.
    pub(crate) fn accept(self) -> &'static str {
        match self {
            Self::Document | Self::Iframe => {
                "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"
            }
            Self::Style => "text/css,*/*;q=0.1",
            Self::Image => "image/avif,image/webp,image/apng,image/svg+xml,image/*,*/*;q=0.8",
            Self::Script | Self::Font | Self::Xhr | Self::Fetch | Self::Other => "*/*",
        }
    }
}

impl fmt::Display for Destination {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
