//! How a load behaves, as its caller sets it.

use std::time::Duration;

use stint_net::{ClientOptions, Identity};

use crate::budget::Budget;

/// The viewport of a load that sets none, as `(width, height)`.
pub const DEFAULT_VIEWPORT: (u32, u32) = (1280, 720);

/// Which of a page's stylesheets are read, for its text to leave out what
/// they hide. Its scripts see none of this.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stylesheets {
    /// None: the text goes by inline styles alone.
    Skip,
    /// Those in the page itself, and what its scripts added.
    Page,
    /// Those, and the external ones, which are fetched for it.
    #[default]
    All,
}

/// A load's settings. Everything here is a default a caller may change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    /// Who the page is told is asking.
    pub identity: Identity,
    /// Timeouts, redirects and proxies, on the network side.
    pub network: ClientOptions,
    /// What the load may spend.
    pub budget: Budget,
    /// Whether the page's scripts run.
    pub scripts: bool,
    /// Automation settings applied before the first document script.
    pub init_scripts: Vec<String>,
    /// Whether every frame's documents run them too, and not the page's
    /// alone.
    pub init_frames: bool,
    /// The viewport, as `(width, height)`, or [`DEFAULT_VIEWPORT`].
    pub viewport: Option<(u32, u32)>,
    pub trace_api: bool,
    pub storage: Option<stint_webapi::storage::Storage>,
    /// Whether timers run at all once the load event fired, for scripts
    /// that finish their work in a `setTimeout`.
    pub timers: bool,
    /// How long to keep running the page's timers after the load event,
    /// waiting for what they do. Zero runs only what is due the moment the
    /// page has loaded.
    pub settle: Duration,
    /// An expression to wait for once the page has loaded: its timers and
    /// requests go on until it is true, the page has nothing left to do or
    /// the budget is spent.
    pub wait_for: Option<String>,
    /// Whether scripts may make dedicated workers. Without it, a page sees
    /// no `Worker` at all, as a browser without them.
    pub workers: bool,
    /// The service workers of the session this load is part of, for pages
    /// to register and be served by. Without them, a page sees no
    /// `navigator.serviceWorker`, and it never does over plain HTTP, but for
    /// one of this machine. As they come, loads with a clone of these
    /// options share them.
    pub service_workers: Option<crate::ServiceWorkers>,
    /// Whether the documents `iframe` elements show are loaded, each as a
    /// frame of its own on the page's isolate, under the same budget.
    /// Without it, an `iframe` shows nothing and fires no `load`.
    pub frames: bool,
    /// The time zone the page is in, by its IANA name. The process's own
    /// otherwise.
    pub timezone: Option<String>,
    /// Which stylesheets are read for the page's text.
    pub stylesheets: Stylesheets,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            identity: Identity::honest(),
            network: ClientOptions::default(),
            budget: Budget::default(),
            scripts: true,
            init_scripts: Vec::new(),
            init_frames: false,
            viewport: None,
            trace_api: false,
            storage: None,
            timers: true,
            settle: Duration::ZERO,
            wait_for: None,
            workers: true,
            service_workers: Some(Default::default()),
            frames: false,
            timezone: None,
            stylesheets: Stylesheets::All,
        }
    }
}

impl Options {
    /// A load with these limits.
    pub fn with_budget(mut self, budget: Budget) -> Self {
        self.budget = budget;
        self
    }

    /// A load that asks for the page as `identity`.
    pub fn with_identity(mut self, identity: Identity) -> Self {
        self.identity = identity;
        self
    }
}
