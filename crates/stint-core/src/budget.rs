//! What a page load may spend, and what puts a stop to it.

use std::time::Duration;

/// The limits of one page load.
///
/// Each limit is a promise to whoever asked for the load: a page cannot
/// hold the engine longer than this, however slow its network is or
/// however much its scripts want to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Budget {
    /// Wall-clock time for the whole load, the network included.
    pub timeout: Duration,
    /// Wall-clock time any one script may take before it is cut off.
    pub script_time: Duration,
    /// The most bytes of the document, or of one script, to read.
    pub max_bytes: usize,
    /// The most scripts one load runs.
    pub max_scripts: usize,
    /// The most timer callbacks to run once the document has loaded.
    pub max_timers: usize,
    /// The most bytes a page may hold while its scripts run, and as much
    /// again in array buffers. Each of its workers may hold a quarter.
    pub max_memory: usize,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(30),
            script_time: Duration::from_secs(10),
            max_bytes: 16 << 20,
            max_scripts: 10_000,
            max_timers: 1_000,
            max_memory: 1 << 30,
        }
    }
}

impl Budget {
    /// A budget no load can realistically exhaust, for tests and tools
    /// that would rather not be stopped.
    pub fn unbounded() -> Self {
        Self {
            timeout: Duration::from_secs(3600 * 24 * 365),
            script_time: Duration::from_secs(3600 * 24),
            max_bytes: usize::MAX,
            max_scripts: usize::MAX,
            max_timers: usize::MAX,
            max_memory: usize::MAX,
        }
    }

    /// The memory of a page's engine. V8's own limit when there is none.
    pub(crate) fn memory(self) -> Option<usize> {
        (self.max_memory != usize::MAX).then_some(self.max_memory)
    }

    /// How much of the timeout is left after `spent`.
    pub fn remaining(self, spent: Duration) -> Duration {
        self.timeout.saturating_sub(spent)
    }
}
