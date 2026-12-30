//! The external stylesheets of a page: fetched for what they say of its
//! text, and kept from the page's scripts, as a browser keeps what another
//! origin's stylesheet says.

use rustc_hash::FxHashMap as HashMap;
use std::cell::RefCell;
use std::sync::Arc;
use std::time::Duration;

use stint_dom::{Computed, Document, NodeKey, ReadStyles, Setting, Sources, Styles};
use stint_net::{Client, Destination, Request};
use tokio::time::Instant;
use url::Url;

use crate::scripts::decode;

/// What the stylesheets of one page may come to, imports included.
const MAX_SHEETS: usize = 256;
const MAX_SHEET: usize = 4 << 20;
const MAX_TOTAL: usize = 16 << 20;
/// The longest a page's text waits for its stylesheets.
const MAX_WAIT: Duration = Duration::from_secs(5);
/// How many are fetched at once, as a browser does of one host.
const AT_ONCE: usize = 6;
/// How deep imports are followed: each level is a round of requests.
const MAX_ROUNDS: usize = 5;

/// The styles scripts gave a document, which are not in it.
#[derive(Default)]
pub(crate) struct Scripted {
    /// What `style` elements hold after `insertRule` and `deleteRule`.
    pub owned: HashMap<NodeKey, String>,
    pub adopted: Vec<String>,
}

/// The stylesheets fetched for a page. One that could not be had is kept as
/// `None`, so that it is asked for once.
#[derive(Default)]
pub(crate) struct Sheets {
    held: HashMap<String, Option<Arc<str>>>,
    bytes: usize,
}

/// Where a document is, and who fetches for it.
pub(crate) struct Site<'a> {
    /// The document's address, or that of the one it was written in.
    pub base: &'a str,
    pub viewport: (u32, u32),
    pub client: &'a Client,
    pub io: &'a tokio::runtime::Handle,
    /// How much longer the load may take.
    pub left: Duration,
}

/// A page's document with what all of its stylesheets come to, those of
/// other origins included. This is for who loads the page: the page's own
/// scripts are not told.
pub struct Cascade<'a> {
    pub document: &'a Document,
    pub computed: &'a Computed,
    pub setting: &'a Setting<'a>,
    /// Every stylesheet that was read: the address it is relative to, and
    /// its CSS.
    pub sheets: &'a [(String, Arc<str>)],
}

impl Sheets {
    /// Look at a document whose stylesheets [`Self::read`] has fetched.
    pub fn look<R>(
        &self,
        document: &Document,
        scripted: &Scripted,
        site: &Site<'_>,
        inspect: impl FnOnce(&Cascade<'_>) -> R,
    ) -> R {
        let page = Url::parse(site.base).ok();
        let base = page.as_ref().map(|page| base_of(document, page));
        let external = |from: Option<&str>, reference: &str| {
            let url = address(base.as_ref(), from, reference)?;
            let css = self.held.get(&url)?.clone()?;
            Some((url, css))
        };
        let sources = Sources {
            external: &external,
            owned: &scripted.owned,
            adopted: &scripted.adopted,
        };
        let root = document.document_node();
        let mut read = ReadStyles::default();
        let computed = Computed::of(document, root, site.viewport, &sources, &mut read, None);
        let own = base.as_ref().map_or(site.base, Url::as_str);
        let mut sheets: Vec<(String, Arc<str>)> = self
            .held
            .iter()
            .filter_map(|(url, css)| Some((url.clone(), css.clone()?)))
            .collect();
        // The map has no order of its own.
        sheets.sort_unstable();
        for key in document.elements_by_tag_name(root, "style") {
            let css = match scripted.owned.get(&key) {
                Some(css) => css.as_str().into(),
                None => document.text_content(key).into(),
            };
            sheets.push((own.to_owned(), css));
        }
        let adopted = scripted.adopted.iter();
        sheets.extend(adopted.map(|css| (own.to_owned(), css.as_str().into())));
        let whole = |reference: &str| {
            address(base.as_ref(), None, reference).unwrap_or_else(|| reference.to_owned())
        };
        inspect(&Cascade {
            document,
            computed: &computed,
            setting: &Setting {
                document,
                address: &whole,
            },
            sheets: &sheets,
        })
    }

    /// What the document's styles come to, with its external stylesheets
    /// fetched if `fetch`. What could not be had is said in `said`.
    pub fn read(
        &mut self,
        document: &Document,
        scripted: &Scripted,
        site: &Site<'_>,
        fetch: bool,
        said: &mut Vec<String>,
    ) -> Styles {
        let page = Url::parse(site.base).ok();
        let base = page.as_ref().map(|page| base_of(document, page));
        let until = Instant::now() + site.left.min(MAX_WAIT);
        for round in 0.. {
            let missing = RefCell::new(Vec::new());
            let external = |from: Option<&str>, reference: &str| {
                let url = address(base.as_ref(), from, reference)?;
                match self.held.get(&url) {
                    Some(css) => css.clone().map(|css| (url, css)),
                    None => {
                        let mut missing = missing.borrow_mut();
                        if !missing.contains(&url) {
                            missing.push(url);
                        }
                        None
                    }
                }
            };
            let sources = Sources {
                external: &external,
                owned: &scripted.owned,
                adopted: &scripted.adopted,
            };
            if fetch && round < MAX_ROUNDS {
                Styles::look_up(document, site.viewport, &sources);
                let wanted = missing.take();
                if let Some(page) = page.as_ref().filter(|_| !wanted.is_empty()) {
                    site.io
                        .block_on(self.fetch(wanted, page, site.client, until, said));
                    continue;
                }
            }
            return Styles::of(document, site.viewport, &sources);
        }
        unreachable!("the last round returns")
    }

    async fn fetch(
        &mut self,
        wanted: Vec<String>,
        page: &Url,
        client: &Client,
        until: Instant,
        said: &mut Vec<String>,
    ) {
        let mut waiting = Vec::new();
        for url in wanted {
            // Whatever comes of it, it is not asked for again.
            self.held.insert(url.clone(), None);
            if self.held.len() > MAX_SHEETS {
                said.push(format!(
                    "Not loaded: a page may have {MAX_SHEETS} stylesheets, and {url} is one more"
                ));
                continue;
            }
            match Url::parse(&url)
                .map(|target| stint_webapi::resources::refused(page, &target).map(str::to_owned))
            {
                Ok(None) => waiting.push(url),
                Ok(Some(why)) => said.push(format!("Failed to load {url}: {why}")),
                Err(_) => {}
            }
        }
        waiting.reverse();
        let mut running = tokio::task::JoinSet::new();
        loop {
            while running.len() < AT_ONCE
                && let Some(url) = waiting.pop()
            {
                let (client, page) = (client.clone(), page.clone());
                running.spawn(async move {
                    let css = one(&client, &page, &url).await;
                    (url, css)
                });
            }
            match tokio::time::timeout_at(until, running.join_next()).await {
                Ok(None) => return,
                Ok(Some(Ok((url, Ok(css))))) => {
                    self.bytes += css.len();
                    if self.bytes > MAX_TOTAL {
                        said.push(format!(
                            "Not loaded: {url} is past what stylesheets may take"
                        ));
                    } else {
                        self.held.insert(url, Some(css.into()));
                    }
                }
                Ok(Some(Ok((url, Err(why))))) => said.push(format!("Failed to load {url}: {why}")),
                Ok(Some(Err(_))) => {}
                Err(_) => {
                    said.push(format!(
                        "{} stylesheets did not arrive in time, so text they hide may be shown",
                        running.len() + waiting.len()
                    ));
                    return;
                }
            }
        }
    }
}

async fn one(client: &Client, page: &Url, url: &str) -> Result<String, String> {
    let request = Request::new(url, Destination::Style).with_referrer(page.as_str());
    let response = client.send(&request).await.map_err(|e| e.to_string())?;
    if let Ok(end) = Url::parse(response.url())
        && let Some(why) = stint_webapi::resources::refused(page, &end)
    {
        return Err(why.into());
    }
    if !response.is_ok() {
        return Err(format!(
            "the server responded with a status of {}",
            response.status()
        ));
    }
    if let Some(mime) = response.mime().filter(|mime| *mime != "text/css") {
        return Err(format!("its MIME type ({mime}) is not text/css"));
    }
    let bytes = response
        .bytes(Some(MAX_SHEET))
        .await
        .map_err(|e| e.to_string())?;
    Ok(decode(&bytes))
}

/// The whole address of a stylesheet named in the document, or in the
/// stylesheet at `from`.
fn address(base: Option<&Url>, from: Option<&str>, reference: &str) -> Option<String> {
    let mut url = match from {
        Some(from) => Url::parse(from).ok()?.join(reference),
        None => base?.join(reference),
    }
    .ok()?;
    url.set_fragment(None);
    Some(url.into())
}

/// What the document's relative URLs are resolved against: what its first
/// `base` element says, or its own address.
fn base_of(document: &Document, page: &Url) -> Url {
    document
        .elements_by_tag_name(document.document_node(), "base")
        .into_iter()
        .find_map(|key| document.attribute(key, "href"))
        .and_then(|href| page.join(href.trim()).ok())
        .unwrap_or_else(|| page.clone())
}
