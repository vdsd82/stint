//! The least time between two requests to one host, so that a load does
//! not arrive all at once where it is not welcome.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use tokio::time::sleep_until;

/// When each host may next be asked. Clones share it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Limiter(Arc<Mutex<HashMap<String, Instant>>>);

impl Limiter {
    /// Wait until a request to `host` may start, when at least `least`
    /// must pass between requests there, and book the next place. The
    /// places are given in the order asked for.
    pub(crate) async fn wait(&self, host: &str, least: Option<Duration>) {
        let Some(least) = least.filter(|least| !least.is_zero()) else {
            return;
        };
        let start = {
            let mut next = self.lock();
            let now = Instant::now();
            let start = next.get(host).copied().unwrap_or(now).max(now);
            next.insert(host.to_owned(), start + least);
            start
        };
        if start > Instant::now() {
            sleep_until(start.into()).await;
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Instant>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
