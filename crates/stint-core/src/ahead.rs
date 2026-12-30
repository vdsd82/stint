//! Asking for scripts before their turn to run, as a browser does: those a
//! document names further down, and what a module imports. They come side by
//! side, and still run one after the other, in the order they always do.
//!
//! What comes ahead goes by the same client as anything else, so whatever
//! the session blocks, watches or writes down holds for it too.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use stint_net::Client;
use stint_webapi::modules::resolve_url;
use stint_webapi::world::is_script_type;
use tokio::sync::Semaphore;
use tokio::task::JoinHandle;
use url::Url;

use crate::budget::Budget;
use crate::scripts::{Code, download};

/// How many scripts are on their way at once.
const AT_ONCE: usize = 8;

/// The most scripts of one page asked for ahead of their turn.
const MOST: usize = 512;

/// A script asked for: the page that asks, its address, and whether as a
/// module.
type Asked = (String, String, bool);

/// One that was asked for, and may not have been sent yet.
pub(crate) struct Coming {
    /// Set by whoever gets to it first: the task when it sends the request,
    /// or the page when it can wait no longer for that.
    begun: Arc<AtomicBool>,
    pub task: JoinHandle<Code>,
}

impl Drop for Coming {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// The scripts of one page that were asked for ahead.
pub(crate) struct Ahead {
    gate: Arc<Semaphore>,
    asked: HashSet<Asked>,
    coming: HashMap<Asked, Coming>,
    /// Who asks other origins for modules. One, so that they share their
    /// connections.
    anonymous: Option<Client>,
}

impl Default for Ahead {
    fn default() -> Self {
        Self {
            gate: Arc::new(Semaphore::new(AT_ONCE)),
            asked: HashSet::new(),
            coming: HashMap::new(),
            anonymous: None,
        }
    }
}

impl Ahead {
    /// Ask for a script of the document at `page`, unless it was before.
    pub fn ask(
        &mut self,
        client: &Client,
        io: &tokio::runtime::Handle,
        budget: Budget,
        page: &str,
        url: &str,
        module: bool,
    ) {
        // A crawler that takes its time asks for what it needs, when it does.
        let options = client.options();
        if options.rate_limit.is_some() || options.robots {
            return;
        }
        if self.asked.len() >= MOST.min(budget.max_scripts)
            || !(url.starts_with("https:") || url.starts_with("http:"))
        {
            return;
        }
        let Ok(origin) = Url::parse(page).map(|page| page.origin().ascii_serialization()) else {
            return;
        };
        let asked = (page.to_owned(), url.to_owned(), module);
        if !self.asked.insert(asked.clone()) {
            return;
        }
        let Ok(transport) = self.transport(client, &origin, url, module) else {
            return;
        };
        let (gate, begun) = (Arc::clone(&self.gate), Arc::new(AtomicBool::new(false)));
        let first = Arc::clone(&begun);
        let (page, url) = (page.to_owned(), url.to_owned());
        let task = io.spawn(async move {
            let _turn = gate.acquire().await;
            if first.swap(true, Ordering::AcqRel) {
                return Err(Vec::new());
            }
            download(&transport, &url, module, &page, &origin, budget.max_bytes).await
        });
        self.coming.insert(asked, Coming { begun, task });
    }

    /// The script on its way, if it was asked for and its request has gone
    /// out. One still waiting for its turn is given up: the page needs it
    /// now, and asks itself.
    pub fn take(&mut self, page: &str, url: &str, module: bool) -> Option<Coming> {
        let coming = self
            .coming
            .remove(&(page.to_owned(), url.to_owned(), module))?;
        coming.begun.swap(true, Ordering::AcqRel).then_some(coming)
    }

    /// Whether a script asked for ahead has yet to come.
    pub fn is_coming(&self, page: &str, url: &str, module: bool) -> bool {
        self.coming
            .get(&(page.to_owned(), url.to_owned(), module))
            .is_some_and(|coming| !coming.task.is_finished())
    }

    /// Who asks for a script: a module of another origin is a CORS fetch,
    /// without cookies.
    pub fn transport(
        &mut self,
        client: &Client,
        origin: &str,
        url: &str,
        module: bool,
    ) -> Result<Client, stint_net::NetError> {
        if !module || !crosses(url, origin) {
            return Ok(client.clone());
        }
        if self.anonymous.is_none() {
            self.anonymous = Some(client.anonymous()?);
        }
        Ok(self.anonymous.clone().expect("made above"))
    }
}

/// Whether `url` is of another origin than `origin`.
pub(crate) fn crosses(url: &str, origin: &str) -> bool {
    Url::parse(url).is_ok_and(|url| url.origin().ascii_serialization() != origin)
}

/// Finds the scripts a document names in its bytes, before the parser gets
/// to them. It may miss some, which are then asked for in their turn.
pub(crate) struct Scan {
    /// The address of the document, and what its relative ones start from.
    page: String,
    base: Option<Url>,
    /// What has come and was not looked at, from the start of a tag on.
    rest: Vec<u8>,
    /// The element being passed over, whose text is no markup or whose
    /// content is not shown.
    within: Option<&'static str>,
}

/// The elements whose content names nothing that is loaded.
const PASSED_OVER: [&str; 9] = [
    "script", "style", "template", "noscript", "textarea", "title", "iframe", "xmp", "svg",
];

/// The longest tag looked at.
const LONGEST: usize = 16 << 10;

impl Scan {
    pub fn new(page: &str) -> Self {
        Self {
            page: page.to_owned(),
            base: Url::parse(page).ok(),
            rest: Vec::new(),
            within: None,
        }
    }

    /// Take in more of the document: the scripts it names, each with whether
    /// it is a module.
    pub fn read(&mut self, bytes: &[u8]) -> Vec<(String, bool)> {
        self.rest.extend_from_slice(bytes);
        let rest = std::mem::take(&mut self.rest);
        let mut found = Vec::new();
        let mut at = 0;
        loop {
            let Some(open) = rest[at..].iter().position(|byte| *byte == b'<') else {
                at = rest.len();
                break;
            };
            at += open;
            let here = &rest[at..];
            if let Some(name) = self.within {
                // `</script` and what ends the name.
                if here.len() < name.len() + 3 {
                    break;
                }
                if here[1] == b'/' && named(&here[2..], name) {
                    self.within = None;
                }
                at += 1;
                continue;
            }
            if here.starts_with(b"<!--") {
                match here[4..].windows(3).position(|end| end == b"-->") {
                    Some(end) => at += 4 + end + 3,
                    None => break,
                }
                continue;
            }
            if b"<!--".starts_with(here) {
                break;
            }
            let Some(length) = tag_length(here) else {
                if here.len() > LONGEST {
                    at += 1;
                    continue;
                }
                break;
            };
            let tag = &here[..length];
            if ["script", "link", "base"]
                .iter()
                .any(|name| named(&tag[1..], name))
            {
                found.extend(self.tag(tag));
            }
            self.within = PASSED_OVER
                .into_iter()
                .find(|name| named(&tag[1..], name) && !(*name == "svg" && tag.ends_with(b"/>")));
            at += length;
        }
        self.rest = rest[at..].to_vec();
        found
    }

    /// The script one tag names, if it is one that would run.
    fn tag(&mut self, tag: &[u8]) -> Option<(String, bool)> {
        let parsed = stint_dom::parse_html(tag);
        let document = &parsed.document;
        let element = document.subtree(document.document_node()).find(|node| {
            ["script", "link", "base"]
                .iter()
                .any(|name| document.is_html_element(*node, name))
        })?;
        let said = |name: &str| document.attribute(element, name).map(str::trim);
        if document.is_html_element(element, "base") {
            // The first one counts.
            if self
                .base
                .as_ref()
                .is_some_and(|base| base.as_str() == self.page)
                && let Some(base) =
                    said("href").and_then(|href| self.base.as_ref()?.join(href).ok())
            {
                self.base = Some(base);
            }
            return None;
        }
        let (address, module) = if document.is_html_element(element, "link") {
            let rel = said("rel")?;
            if !rel
                .split_ascii_whitespace()
                .any(|rel| rel.eq_ignore_ascii_case("modulepreload"))
            {
                return None;
            }
            (said("href")?, true)
        } else {
            let kind = said("type").unwrap_or("");
            let module = kind.eq_ignore_ascii_case("module");
            if !module
                && (said("nomodule").is_some()
                    || said("language").is_some()
                    || !(kind.is_empty() || is_script_type(kind)))
            {
                return None;
            }
            (said("src")?, module)
        };
        if address.is_empty() {
            return None;
        }
        let url = self.base.as_ref()?.join(address).ok()?;
        // Nothing a page may not load as a module, or in the open.
        resolve_url(&self.page, &self.page, url.as_str()).map(|url| (url, module))
    }
}

/// Whether a tag's name, which `bytes` starts with, is `name`.
fn named(bytes: &[u8], name: &str) -> bool {
    bytes.len() > name.len()
        && bytes[..name.len()].eq_ignore_ascii_case(name.as_bytes())
        && matches!(
            bytes[name.len()],
            b' ' | b'\t' | b'\n' | b'\r' | 0x0c | b'/' | b'>'
        )
}

/// How long the tag is that `bytes` starts with, its quoted values passed
/// over. `None` when its end has not come.
fn tag_length(bytes: &[u8]) -> Option<usize> {
    if !bytes.get(1)?.is_ascii_alphabetic() {
        return Some(1);
    }
    let (mut quote, mut value) = (None, false);
    for (at, byte) in bytes.iter().enumerate() {
        match (quote, *byte) {
            (Some(open), byte) if byte == open => quote = None,
            (Some(_), _) => {}
            (None, b'>') => return Some(at + 1),
            (None, b'"' | b'\'') if value => quote = Some(*byte),
            (None, byte) => value = byte == b'=' || value && byte.is_ascii_whitespace(),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const HTML: &str = r#"<!doctype html><title><script src=t.js></script></title>
        <!-- <script src=comment.js></script> --><link rel=stylesheet href=a.css>
        <script>"<script src=text.js>"</script><script src="a.js?x=1&amp;y=>"></script>
        <template><script src=template.js></script></template>
        <noscript><script src=no.js></script></noscript>
        <link rel="preload modulepreload" href='/m.js'><SCRIPT TYPE=module SRC=n.js></SCRIPT>
        <script nomodule src=old.js></script><script type=text/plain src=data.js></script>
        <script src=data:text/javascript,1></script><script src=></script>
        <base href=/deep/><script defer src=b.js></script><script src=//other.test/c.js></script>"#;

    fn found(step: usize) -> Vec<(String, bool)> {
        let mut scan = Scan::new("https://a.test/dir/page");
        let pieces = HTML.as_bytes().chunks(step);
        pieces.flat_map(|piece| scan.read(piece)).collect()
    }

    #[test]
    fn a_scan_finds_what_would_run_however_it_arrives() {
        let wanted = [
            ("https://a.test/dir/a.js?x=1&y=%3E", false),
            ("https://a.test/m.js", true),
            ("https://a.test/dir/n.js", true),
            ("https://a.test/deep/b.js", false),
            ("https://other.test/c.js", false),
        ]
        .map(|(url, module)| (url.to_owned(), module));
        for step in [1, 2, 7, 64, HTML.len()] {
            assert_eq!(found(step), wanted, "{step} bytes at a time");
        }
    }
}
