//! How a load behaves, as its caller sets it.

use std::time::Duration;

use stint_net::{ClientOptions, Identity};

use crate::budget::Budget;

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
    /// Whether scripts may make dedicated workers. Without it, a page sees
    /// no `Worker` at all, as a browser without them.
    pub workers: bool,
    /// Whether the documents `iframe` elements show are loaded, each as a
    /// frame of its own on the page's isolate, under the same budget.
    /// Without it, an `iframe` shows nothing and fires no `load`.
    pub frames: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            identity: Identity::honest(),
            network: ClientOptions::default(),
            budget: Budget::default(),
            scripts: true,
            init_scripts: Vec::new(),
            viewport: None,
            trace_api: false,
            storage: None,
            timers: true,
            settle: Duration::ZERO,
            workers: true,
            frames: false,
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
