//! Off-thread subresource downloads. Only owned strings cross threads.
//! Dropping the queue aborts all outstanding tasks.
use std::collections::HashMap;
use stint_net::Client;
use stint_webapi::resources::Pending;
use tokio::task::JoinSet;

use crate::cors;
use crate::page::Page;

#[derive(Default)]
pub(crate) struct Downloads {
    tasks: JoinSet<(usize, Reply)>,
    pending: HashMap<usize, Pending>,
    count: usize,
    /// The client for other origins, made when one is first asked.
    outside: Option<Client>,
}

#[derive(Default)]
pub(crate) struct Reply {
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
    pub fn start(&mut self, page: &mut Page, client: &Client, io: &tokio::runtime::Handle) -> bool {
        let budget = page.budget();
        while self.pending.len() < 6 {
            let Some(mut pending) = page.world(|w| w.requests.pop_front()) else {
                break;
            };
            if self.count >= budget.max_scripts {
                return false;
            }
            self.count += 1;
            let id = self.count;
            let body = pending.call.body.take();
            let mut call = pending.call.clone();
            call.body = body;
            self.pending.insert(id, pending);
            let client = client.clone();
            let outside = if call.cross_origin {
                if self.outside.is_none() {
                    self.outside = client.anonymous().ok();
                }
                self.outside.clone()
            } else {
                None
            };
            let page_url = page.url();
            let origin = page.world(|w| w.origin());
            self.tasks.spawn_on(
                async move {
                    let reply = if call.cross_origin && outside.is_none() {
                        Err(String::new())
                    } else {
                        let limit = budget.max_bytes;
                        cors::send(&client, outside.as_ref(), call, &page_url, &origin, limit).await
                    };
                    let reply = reply.unwrap_or_else(|error| Reply {
                        error: Some(error).filter(|text| !text.is_empty()),
                        ..Reply::default()
                    });
                    (id, reply)
                },
                io,
            );
        }
        true
    }
    pub fn active(&self) -> bool {
        !self.pending.is_empty()
    }
    pub fn poll(&mut self) -> Option<(Pending, Reply)> {
        let (id, reply) = self.tasks.try_join_next()?.ok()?;
        Some((self.pending.remove(&id)?, reply))
    }
}
