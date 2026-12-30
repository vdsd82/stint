//! Off-thread subresource downloads. Only owned strings cross threads.
//! Dropping the queue aborts all outstanding tasks.
use std::collections::HashMap;
use stint_net::Client;
use stint_webapi::resources::{Kept, Pending};
use tokio::task::JoinSet;

use crate::budget::Budget;
use crate::page::Page;

#[derive(Default)]
pub(crate) struct Downloads {
    pub trace: bool,
    /// The service workers that may answer instead of the network.
    pub workers: Option<std::sync::Arc<crate::service::Shared>>,
    tasks: JoinSet<()>,
    events: Option<(Sender, tokio::sync::mpsc::Receiver<(usize, Reply)>)>,
    /// What was asked for, by task: the frame that asked, and its request.
    pending: HashMap<usize, (usize, Pending)>,
    count: usize,
    /// The number of the last task. None is used twice: earlier ones may still
    /// be on their way when the count starts anew.
    last: usize,
    /// The client for other origins, made when one is first asked.
    outside: Option<Client>,
}

pub(crate) type Sender = tokio::sync::mpsc::Sender<(usize, Reply)>;

#[derive(Default)]
pub(crate) struct Reply {
    pub url: String,
    pub redirected: bool,
    pub foreign: bool,
    pub stage: &'static str,
    pub bytes: Vec<u8>,
    pub status: u16,
    pub text: String,
    pub mime: String,
    /// The headers the page may read.
    pub headers: Vec<(String, String)>,
    /// The page learns only that there was an answer.
    pub opaque: bool,
    /// What the console is to say about a failure.
    pub error: Option<String>,
}

/// A traced load keeps at most this many calls.
pub(crate) const MAX_CALLS: usize = 1000;

/// What the page already holds for a request, or the console's reason that
/// it does not, as a browser's network layer words it.
pub(crate) fn answer(kept: Kept, url: &str) -> Result<Reply, String> {
    match kept {
        Kept::Blob(blob) => Ok(Reply {
            status: 200,
            url: url.into(),
            text: blob.text(),
            mime: blob.kind.clone(),
            headers: blob.headers(),
            ..Reply::default()
        }),
        Kept::Missing => Err(format!("GET {url} net::ERR_FILE_NOT_FOUND")),
    }
}

/// Metadata only. Do not retain cookies, request headers or bodies.
#[derive(Clone, Debug)]
pub struct ApiCall {
    /// The whole address, for repeating the request. Never report it.
    pub url: Private,
    pub path: String,
    /// The names of the query's parameters, without their values.
    pub query: Vec<String>,
    pub mime: String,
    /// The structure of a successful JSON answer.
    pub shape: Option<crate::shape::Shape>,
    pub xhr: bool,
    pub status: u16,
    pub bytes: usize,
}

/// Text that debug output leaves out.
#[derive(Clone)]
pub struct Private(pub String);

impl std::fmt::Debug for Private {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<private>")
    }
}

impl ApiCall {
    pub(crate) fn new(origin: &str, request: &Pending, reply: &Reply) -> Self {
        let target = request.call.url.strip_prefix(origin).unwrap_or("/");
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let mut names: Vec<String> = url::form_urlencoded::parse(query.as_bytes())
            .map(|(name, _)| name.into_owned())
            .filter(|name| crate::shape::is_name(name))
            .collect();
        names.sort();
        names.dedup();
        let json = (200..300).contains(&reply.status) && reply.mime.contains("json");
        Self {
            url: Private(request.call.url.clone()),
            path: path.into(),
            query: names,
            mime: reply.mime.clone(),
            shape: json
                .then(|| crate::shape::Shape::parse(&reply.text))
                .flatten(),
            xhr: request.call.xhr,
            status: reply.status,
            bytes: reply.text.len(),
        }
    }
}

impl Downloads {
    /// Start fetching what any frame's scripts ask for.
    pub fn start(&mut self, page: &mut Page, client: &Client, io: &tokio::runtime::Handle) -> bool {
        let budget = page.budget();
        let mut frame = 0;
        let take = || {
            while frame < page.frame_count() {
                let request = page.world_in(frame, |w| w.requests.pop_front());
                if let Some(request) = request {
                    let url = page.url_in(frame);
                    let origin = page.world_in(frame, |w| w.origin());
                    return Some((frame, request, url, origin));
                }
                frame += 1;
            }
            None
        };
        self.launch(budget, client, io, take)
    }

    /// Start fetching what a world asks for, six at most at a time, and
    /// come back for more. `false` once the budget's scripts are spent.
    /// `take` takes the next request from the world, which only the thread
    /// it lives on may, saying which frame asked, and from what address
    /// and origin.
    pub fn launch(
        &mut self,
        budget: Budget,
        client: &Client,
        io: &tokio::runtime::Handle,
        mut take: impl FnMut() -> Option<(usize, Pending, String, String)>,
    ) -> bool {
        while self.pending.len() < 6 {
            let Some((frame, mut pending, page, origin)) = take() else {
                break;
            };
            if self.count >= budget.max_scripts {
                return false;
            }
            self.count += 1;
            self.last += 1;
            let id = self.last;
            let body = pending.call.body.take();
            let mut call = pending.call.clone();
            call.body = body;
            self.pending.insert(id, (frame, pending));
            let client = client.clone();
            let outside = if call.cross_origin {
                if self.outside.is_none() {
                    self.outside = client.anonymous().ok();
                }
                self.outside.clone()
            } else {
                None
            };
            let workers = self.workers.clone();
            let trace = self.trace && call.method == "GET";
            let events = self
                .events
                .get_or_insert_with(|| tokio::sync::mpsc::channel(24))
                .0
                .clone();
            self.tasks.spawn_on(
                async move {
                    let limit = budget.max_bytes;
                    let reply = match call.stored.take() {
                        // A blob URL is answered from what the page holds.
                        Some(kept) => answer(kept, &call.url),
                        None if call.cross_origin && outside.is_none() => Err(String::new()),
                        None => {
                            crate::service::send(
                                workers.as_deref(),
                                &client,
                                outside.as_ref(),
                                call,
                                crate::scripts::Site {
                                    url: &page,
                                    origin: &origin,
                                },
                                limit,
                                Some((id, &events, trace)),
                            )
                            .await
                        }
                    };
                    let reply = reply.unwrap_or_else(|error| Reply {
                        error: Some(error).filter(|text| !text.is_empty()),
                        ..Reply::default()
                    });
                    let _ = events.send((id, reply)).await;
                },
                io,
            );
        }
        true
    }
    /// Count from nothing again, for another load.
    pub fn renew(&mut self) {
        self.count = self.pending.len();
    }
    /// Bring a frame no more of what its last document asked for.
    pub fn forget(&mut self, frame: usize) {
        self.pending.retain(|_, (asker, _)| *asker != frame);
    }
    pub fn active(&self) -> bool {
        !self.pending.is_empty()
    }
    /// What a download brought: the frame that asked, its request, and
    /// the reply.
    pub fn poll(&mut self) -> Option<(usize, Pending, Reply)> {
        while self.tasks.try_join_next().is_some() {}
        let (id, mut reply) = self.events.as_mut()?.1.try_recv().ok()?;
        let (frame, mut pending) = if matches!(reply.stage, "headers" | "chunk") {
            self.pending.get(&id)?.clone()
        } else {
            self.pending.remove(&id)?
        };
        pending.stage = reply.stage;
        pending.redirected = reply.redirected;
        pending.bytes = std::mem::take(&mut reply.bytes);
        pending.call.cross_origin |= reply.foreign;
        if !reply.url.is_empty() {
            pending.call.url = std::mem::take(&mut reply.url);
        }
        Some((frame, pending, reply))
    }
}
