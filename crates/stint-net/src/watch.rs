//! Watching a session's requests, and answering for them: what a debugger's
//! network view and request interception are made of.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use bytes::Bytes;

use crate::error::{ErrorKind, NetError};
use crate::request::Request;

/// What is to become of a request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Let it go, changed where the caller says so.
    Continue(Changes),
    /// Answer it with this, asking nobody.
    Fulfil {
        status: u16,
        headers: Vec<(String, String)>,
        body: Bytes,
    },
    /// Fail it, for this reason.
    Fail(String),
}

/// What to change in a request before it goes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    pub url: Option<String>,
    pub method: Option<String>,
    /// Sent besides the request's own, in place of those of the same name.
    pub headers: Vec<(String, String)>,
    pub body: Option<Bytes>,
}

/// What became of a request: it is answered and then finished, or it fails.
#[derive(Debug)]
pub enum Ending<'a> {
    Answered {
        url: &'a str,
        status: u16,
        headers: &'a [(String, String)],
        /// Whether its body goes on for as long as the page, so that nothing
        /// more is said of it.
        lasting: bool,
    },
    /// The body has come, and is this unless it was too long to keep.
    Finished(Option<&'a Bytes>),
    Failed(&'a NetError),
}

/// Asked about every request a client sends.
///
/// The page has a watched body as it comes, and its end once the watch does.
pub trait Watch: Send + Sync {
    /// A request is about to go. The number is handed back with its ending.
    fn before<'a>(
        &'a self,
        request: &'a Request,
        headers: &'a [(String, String)],
    ) -> Pin<Box<dyn Future<Output = (u64, Verdict)> + Send + 'a>>;

    fn after(&self, id: u64, request: &Request, ending: Ending<'_>);
}

/// A request whose watch is to hear how it ended, also when nobody waits for
/// it any more.
pub(crate) struct Watched {
    pub watch: Arc<dyn Watch>,
    pub id: u64,
    pub request: Request,
    pub over: bool,
}

impl Watched {
    pub fn tell(&mut self, ending: Ending<'_>) {
        self.over = !matches!(ending, Ending::Answered { lasting: false, .. });
        self.watch.after(self.id, &self.request, ending);
    }
}

impl Drop for Watched {
    fn drop(&mut self) {
        if !self.over {
            let error = NetError::new(ErrorKind::Body, "net::ERR_ABORTED");
            self.tell(Ending::Failed(&error));
        }
    }
}

/// A watch, or none.
#[derive(Clone, Default)]
pub(crate) struct Watcher(pub Option<Arc<dyn Watch>>);

impl fmt::Debug for Watcher {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Watcher({})", self.0.is_some())
    }
}
