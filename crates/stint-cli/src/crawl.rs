//! Reading a whole site: following its links and its sitemaps, a few pages
//! at a time, while the client asks how far it has got.
use crate::{
    http::{lock, session_id},
    service::{Failure, Gate, Request, validate_url},
    tab::{Shared, Tab},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, Condvar, Mutex, PoisonError},
    time::{Duration, Instant},
};
use stint_core::Options;
use tokio::runtime::Handle;
use url::Url;

/// Crawls kept at once, and how long one that is over is kept for.
const KEPT: usize = 8;
const KEPT_FOR: Duration = Duration::from_secs(3600);
/// The most one crawl holds, and one answer about it.
const MAX_BYTES: usize = 64 << 20;
const MAX_ANSWER: usize = 16 << 20;
/// How much of a site's sitemaps is read.
const MAX_SITEMAPS: usize = 10;
const MAX_SITEMAP: usize = 10 << 20;
const MAX_LISTED: usize = 20_000;

/// Whether a site's sitemaps are read.
#[derive(Deserialize, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Sitemap {
    /// Beside the links of the page. Its scripts are run only if its HTML has
    /// few links or the site lists nothing
    Include,
    /// The links of the page alone, as its scripts left them
    Skip,
    /// What the sitemaps list alone. The page is not loaded
    Only,
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct Ask {
    url: String,
    limit: usize,
    max_depth: usize,
    /// Which addresses to read, `*` standing for anything. One that starts
    /// with `/` is about the path.
    include: Vec<String>,
    exclude: Vec<String>,
    sitemap: Sitemap,
    subdomains: bool,
    obey_robots: bool,
    /// The least time between two requests to a host, in milliseconds.
    delay: u64,
    concurrency: usize,
    /// What to read of each page, as `/v1/scrape` has it.
    scrape: Request,
    webhook: Option<Webhook>,
}

/// Where to tell of a crawl as it goes, so that nobody has to ask.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Webhook {
    url: String,
    /// Sent with it, such as a secret its receiver knows.
    #[serde(default)]
    headers: std::collections::BTreeMap<String, String>,
    /// `page` for each page as it is read, and `completed` at the end.
    #[serde(default)]
    events: Vec<Event>,
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Event {
    Page,
    Completed,
}

impl Webhook {
    fn check(&self) -> Result<(), String> {
        validate_url(&self.url)?;
        let own = |(name, value): (&String, &String)| {
            crate::service::sendable(name, value) && !name.eq_ignore_ascii_case("content-type")
        };
        if self.headers.len() > 16 || !self.headers.iter().all(own) {
            return Err("webhook.headers holds up to 16 headers that may be sent".into());
        }
        Ok(())
    }
    /// Tell it, three times at most. It has the pages' settings, but none of
    /// their cookies.
    fn tell(&self, io: &Handle, event: Event, about: &Value) -> Result<(), String> {
        let wanted = self.events.is_empty() && event == Event::Completed;
        if !wanted && !self.events.contains(&event) {
            return Ok(());
        }
        let network = crate::tab::usual().network;
        let client = stint_net::Client::new(stint_net::Identity::honest(), &network);
        let client = client.and_then(|client| client.anonymous());
        let client = client.map_err(|e| e.to_string())?;
        let mut request = stint_net::Request::new(&self.url, stint_net::Destination::Other)
            .with_method("POST")
            .with_header("content-type", "application/json")
            .with_body(about.to_string().into_bytes());
        for (name, value) in &self.headers {
            request = request.with_header(name, value);
        }
        let mut why = String::new();
        for wait in [0, 1, 4] {
            std::thread::sleep(Duration::from_secs(wait));
            let sent = async {
                tokio::time::timeout(Duration::from_secs(10), client.send(&request)).await
            };
            why = match io.block_on(sent) {
                Ok(Ok(answer)) if answer.is_ok() => return Ok(()),
                Ok(Ok(answer)) => format!("status {}", answer.status()),
                Ok(Err(e)) => e.to_string(),
                Err(_) => "timed out".into(),
            };
        }
        Err(format!("The webhook was not told: {why}"))
    }
}

impl Default for Ask {
    fn default() -> Self {
        Self {
            url: String::new(),
            limit: 50,
            max_depth: 3,
            include: Vec::new(),
            exclude: Vec::new(),
            sitemap: Sitemap::Include,
            subdomains: false,
            obey_robots: true,
            delay: 0,
            concurrency: 2,
            scrape: Request::default(),
            webhook: None,
        }
    }
}

/// The names an [`Ask`] knows its parts by.
#[cfg(test)]
pub fn accepts(ask: &Value) -> Result<(), String> {
    serde_json::from_value::<Ask>(ask.clone())
        .map(drop)
        .map_err(|e| e.to_string())
}

#[derive(Default)]
struct State {
    waiting: VecDeque<(String, usize)>,
    /// Every address that waits or has been asked for, and every one that
    /// answered.
    seen: HashSet<String>,
    shown: HashSet<String>,
    going: usize,
    results: Vec<Value>,
    failed: usize,
    bytes: usize,
    warnings: Vec<String>,
    /// Why it ended, and when.
    ended: Option<(&'static str, Instant)>,
}

pub struct Crawl {
    id: String,
    ask: Ask,
    start: Url,
    state: Mutex<State>,
    changed: Condvar,
}

/// An address without what follows `#`, if it is one to ask for.
fn plain(url: &str) -> Option<Url> {
    let mut url = Url::parse(url).ok()?;
    url.set_fragment(None);
    validate_url(url.as_str()).ok()?;
    Some(url)
}

fn like(pattern: &str, url: &Url) -> bool {
    if pattern.starts_with('/') {
        stint_net::like(pattern, url.path())
    } else {
        stint_net::like(pattern, url.as_str())
    }
}

impl Ask {
    /// Whether a page is of the site.
    fn at_home(&self, start: &Url, url: &Url) -> bool {
        at_home(start, url, self.subdomains)
    }
    fn wants(&self, start: &Url, url: &Url) -> bool {
        self.at_home(start, url)
            && (self.include.is_empty() || self.include.iter().any(|p| like(p, url)))
            && !self.exclude.iter().any(|p| like(p, url))
    }
}

fn at_home(start: &Url, url: &Url, subdomains: bool) -> bool {
    let (Some(home), Some(host)) = (start.host_str(), url.host_str()) else {
        return false;
    };
    // A site is one over HTTP and HTTPS, with `www.` and without.
    let bare = |host: &str| host.strip_prefix("www.").unwrap_or(host).to_owned();
    let (home, host) = (bare(home), bare(host));
    start.port() == url.port()
        && (home == host || subdomains && host.ends_with(&format!(".{home}")))
}

/// The addresses in a sitemap, and whether they are of other sitemaps.
fn listed(xml: &str) -> (Vec<String>, bool) {
    let mut found = Vec::new();
    let mut rest = xml;
    while let Some(at) = rest.find("<loc>") {
        rest = &rest[at + 5..];
        let Some(end) = rest.find("</loc>") else {
            break;
        };
        let text = rest[..end].trim();
        let text = text
            .strip_prefix("<![CDATA[")
            .and_then(|text| text.strip_suffix("]]>"))
            .unwrap_or(text)
            .trim();
        let text = text
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'")
            .replace("&amp;", "&");
        found.push(text);
        rest = &rest[end..];
        if found.len() >= MAX_LISTED {
            break;
        }
    }
    (found, xml.contains("<sitemapindex"))
}

/// The addresses a site's sitemaps list: those its `robots.txt` names, or
/// the one at the usual place. Those not read `within` this long are left out.
pub fn sitemaps(
    io: &Handle,
    session: &Shared,
    options: &Options,
    start: &Url,
    within: Duration,
) -> Vec<Url> {
    let began = Instant::now();
    let get = |url: &str| {
        let mut options = options.clone();
        let left = within.saturating_sub(began.elapsed());
        options.budget.timeout = options.budget.timeout.min(left);
        let (status, body) = session.get(io, &options, url, MAX_SITEMAP).ok()?;
        (status == 200).then(|| String::from_utf8_lossy(&body).into_owned())
    };
    let at = |path: &str| start.join(path).ok().map(String::from);
    let mut waiting: Vec<String> = Vec::new();
    if let Some(robots) = at("/robots.txt").and_then(|url| get(&url)) {
        for line in robots.lines() {
            if let Some((name, url)) = line.split_once(':')
                && name.trim().eq_ignore_ascii_case("sitemap")
                && let Ok(url) = start.join(url.trim())
            {
                waiting.push(url.into());
            }
        }
    }
    if waiting.is_empty() {
        waiting.extend(at("/sitemap.xml"));
    }
    let (mut asked, mut found) = (HashSet::new(), Vec::new());
    while !waiting.is_empty() {
        // A sitemap elsewhere is one the site names itself.
        waiting.retain(|url| {
            asked.len() < MAX_SITEMAPS && plain(url).is_some() && asked.insert(url.clone())
        });
        // Those of one sitemap at once, and what they list in their order.
        let read: Vec<_> = std::thread::scope(|scope| {
            let get = &get;
            let reads: Vec<_> = waiting
                .iter()
                .map(|url| scope.spawn(move || get(url)))
                .collect();
            reads.into_iter().map(|read| read.join()).collect()
        });
        waiting.clear();
        for xml in read.into_iter().filter_map(|read| read.ok().flatten()) {
            let (urls, of_sitemaps) = listed(&xml);
            if of_sitemaps {
                waiting.extend(urls);
            } else {
                let left = MAX_LISTED - found.len();
                found.extend(urls.iter().filter_map(|url| plain(url)).take(left));
            }
        }
    }
    found
}

/// The addresses of the page's site: those the page links to, then those the
/// site's sitemaps list.
///
/// Running a page's scripts takes most of the time, and is for links that only
/// they make. So they are left alone if the HTML has links of its own and the
/// sitemaps list the rest.
pub fn map(io: &Handle, url: &str, sitemap: Sitemap, settle: Duration) -> Result<Value, String> {
    /// How many links of its own say that a page's HTML is not a mere shell.
    const ENOUGH: usize = 10;
    /// How long the sitemaps may take.
    const WITHIN: Duration = Duration::from_secs(8);
    let start = Url::parse(url).map_err(|e| e.to_string())?;
    let session = Shared::default();
    let load = |scripts: bool| -> Result<(Vec<String>, String), String> {
        let mut tab = Tab::new(io, session.new_tab());
        if scripts {
            tab.settle = settle;
        } else {
            tab.options.scripts = false;
            tab.options.stylesheets = stint_core::Stylesheets::Skip;
        }
        tab.load(url)?;
        let links = crate::query::read(&tab, "map", None)?;
        let links = serde_json::from_str(&links).map_err(|e| e.to_string())?;
        Ok((links, tab.url.clone()))
    };
    std::thread::scope(|scope| {
        let listed = (sitemap != Sitemap::Skip)
            .then(|| scope.spawn(|| sitemaps(io, &session, &crate::tab::usual(), &start, WITHIN)));
        let listed = || listed.map_or_else(Vec::new, |read| read.join().unwrap_or_default());
        let (mut found, home, listed) = match sitemap {
            Sitemap::Only => (vec![], url.to_owned(), listed()),
            Sitemap::Skip => {
                let (links, home) = load(true)?;
                (links, home, vec![])
            }
            Sitemap::Include => {
                let quick = settle
                    .is_zero()
                    .then(|| load(false).ok())
                    .flatten()
                    .filter(|(links, _)| links.len() >= ENOUGH);
                match quick {
                    Some((links, home)) => match listed() {
                        listed if !listed.is_empty() => (links, home, listed),
                        _ => {
                            let (links, home) = load(true)?;
                            (links, home, vec![])
                        }
                    },
                    None => {
                        let (links, home) = load(true)?;
                        (links, home, listed())
                    }
                }
            }
        };
        let home = Url::parse(&home).unwrap_or_else(|_| start.clone());
        let mine = listed.into_iter().filter(|url| at_home(&home, url, false));
        found.extend(mine.map(String::from));
        let mut seen = HashSet::new();
        found.retain(|url| seen.insert(url.clone()));
        Ok(json!(found))
    })
}

impl Crawl {
    /// Let these wait, if they are wanted and new. At most as many as could
    /// ever be read.
    fn add(&self, state: &mut State, urls: impl IntoIterator<Item = Url>, depth: usize) {
        for url in urls {
            if state.seen.len() >= MAX_LISTED {
                return;
            }
            if self.ask.wants(&self.start, &url) && !state.seen.contains(url.as_str()) {
                state.seen.insert(url.clone().into());
                state.waiting.push_back((url.into(), depth));
            }
        }
    }

    fn over(&self) -> bool {
        lock(&self.state).ended.is_some()
    }

    fn end(&self, how: &'static str) {
        let mut state = lock(&self.state);
        if state.ended.is_none() {
            state.ended = Some((how, Instant::now()));
            state.waiting.clear();
        }
        self.changed.notify_all();
    }

    /// The next page to read, once there is one, or nothing when all is
    /// read.
    fn next(&self) -> Option<(String, usize)> {
        let mut state = lock(&self.state);
        loop {
            if state.ended.is_some() || state.results.len() + state.going >= self.ask.limit {
                return None;
            }
            if let Some(next) = state.waiting.pop_front() {
                state.going += 1;
                return Some(next);
            }
            if state.going == 0 {
                return None;
            }
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Read a page: what the client asked for, and where it leads.
    fn read(&self, tab: &mut Tab, url: &str, depth: usize) -> Result<(Value, Vec<Url>), Failure> {
        let mut page = self.ask.scrape.page(tab, Some(url))?;
        let landed = plain(&tab.url).filter(|url| self.ask.at_home(&self.start, url));
        let landed = landed.ok_or_else(|| {
            Failure::new(
                "redirected",
                format!("It leads to another site: {}", tab.url),
            )
        })?;
        page["requested"] = json!(url);
        page["depth"] = json!(depth);
        let mut links = vec![landed];
        if depth < self.ask.max_depth && self.ask.sitemap != Sitemap::Only {
            let script = "Array.from(document.querySelectorAll('a[href],area[href]'),a=>a.href)";
            let found = crate::query::evaluate(tab, script.into()).unwrap_or_default();
            let found = found.as_array().into_iter().flatten();
            links.extend(found.filter_map(|link| plain(link.as_str()?)));
        }
        Ok((page, links))
    }

    fn work(&self, io: &Handle, gate: &Gate, session: &Shared) {
        while let Some((url, depth)) = self.next() {
            let read = gate.enter(Duration::from_secs(600)).and_then(|_room| {
                let mut tab = Tab::new(io, session.new_tab());
                self.read(&mut tab, &url, depth)
            });
            let mut state = lock(&self.state);
            state.going -= 1;
            let result = match read {
                Ok((page, mut links)) => {
                    let landed: String = links.remove(0).into();
                    state.seen.insert(landed.clone());
                    self.add(&mut state, links, depth + 1);
                    // Two addresses may lead to one page.
                    state.shown.insert(landed).then_some(page)
                }
                Err(failure) => {
                    let mut error = failure.json();
                    error["url"] = json!(url);
                    error["depth"] = json!(depth);
                    state.failed += 1;
                    Some(error)
                }
            };
            let told = result.clone().filter(|_| state.ended.is_none());
            if state.ended.is_none()
                && let Some(result) = result
            {
                state.bytes += result.to_string().len();
                if state.bytes > MAX_BYTES {
                    let why = "It stopped at 64 MiB of results. Ask for fewer formats";
                    state.warnings.push(why.into());
                    state.ended = Some(("completed", Instant::now()));
                } else {
                    state.results.push(result);
                }
            }
            drop(state);
            self.changed.notify_all();
            if let Some(page) = told {
                self.tell(
                    io,
                    Event::Page,
                    json!({"event":"page","id":self.id,"page":page}),
                );
            }
        }
    }

    /// Tell the client's webhook, if there is one. That it could not be is
    /// said once.
    fn tell(&self, io: &Handle, event: Event, about: Value) {
        if let Some(hook) = &self.ask.webhook
            && let Err(why) = hook.tell(io, event, &about)
        {
            let mut state = lock(&self.state);
            if !state.warnings.contains(&why) {
                state.warnings.push(why);
            }
        }
    }

    fn run(&self, io: &Handle, gate: &Gate) {
        let session = Shared::default();
        let options = self.ask.scrape.options(crate::tab::usual());
        if let Err(failure) = self.ask.scrape.prepare(&session, self.start.as_str()) {
            lock(&self.state).warnings.push(failure.message);
        }
        if self.ask.sitemap != Sitemap::Skip {
            let urls = sitemaps(io, &session, &options, &self.start, Duration::MAX);
            let mut state = lock(&self.state);
            if urls.is_empty() && self.ask.sitemap == Sitemap::Only {
                state
                    .warnings
                    .push("The site lists no pages in a sitemap".into());
            }
            self.add(&mut state, urls, 0);
        }
        std::thread::scope(|scope| {
            for _ in 0..self.ask.concurrency {
                scope.spawn(|| self.work(io, gate, &session));
            }
        });
        self.end("completed");
        let mut about = self.summary();
        about["event"] = json!("completed");
        self.tell(io, Event::Completed, about);
    }

    fn summary(&self) -> Value {
        let id = &self.id;
        let state = lock(&self.state);
        json!({"id":id,"url":self.ask.url,"status":state.ended.map_or("running", |(how, _)| how),
            "completed":state.results.len() - state.failed,"failed":state.failed,
            "waiting":state.waiting.len() + state.going,"limit":self.ask.limit,"warnings":state.warnings})
    }
}

/// The crawls clients have started.
#[derive(Default)]
pub struct Crawls(Mutex<HashMap<String, Arc<Crawl>>>);

impl Crawls {
    pub fn start(&self, io: &Handle, gate: &Arc<Gate>, ask: Value) -> Result<Value, Failure> {
        let mut ask: Ask = serde_json::from_value(ask).map_err(Failure::invalid)?;
        validate_url(&ask.url).map_err(Failure::invalid)?;
        let start = plain(&ask.url).ok_or_else(|| Failure::invalid("Invalid URL"))?;
        if !(1..=1000).contains(&ask.limit)
            || ask.max_depth > 20
            || !(1..=8).contains(&ask.concurrency)
            || ask.delay > 60_000
            || ask.include.len() + ask.exclude.len() > 64
        {
            return Err(Failure::invalid(
                "Limits: limit 1..1000, maxDepth 20, concurrency 1..8, delay 60000 ms, 64 patterns",
            ));
        }
        // `url` stands for each page of the crawl.
        if ask.scrape.names_a_page() {
            return Err(Failure::invalid(
                "scrape says what to read of each page: leave out url, urls, html, session and previous",
            ));
        }
        ask.scrape.validate("crawl").map_err(Failure::invalid)?;
        if let Some(hook) = &ask.webhook {
            hook.check().map_err(Failure::invalid)?;
        }
        ask.scrape.politely(ask.obey_robots, ask.delay);
        let id = session_id();
        let crawl = Arc::new(Crawl {
            id: id.clone(),
            start: start.clone(),
            state: Mutex::default(),
            changed: Condvar::new(),
            ask,
        });
        // The first page is read whatever the patterns say.
        if crawl.ask.sitemap != Sitemap::Only {
            let mut state = lock(&crawl.state);
            state.seen.insert(start.clone().into());
            state.waiting.push_back((start.into(), 0));
        }
        let mut kept = lock(&self.0);
        let ended = |crawl: &Crawl| lock(&crawl.state).ended.map(|(_, at)| at);
        kept.retain(|_, crawl| ended(crawl).is_none_or(|at| at.elapsed() < KEPT_FOR));
        if kept.len() >= KEPT {
            let oldest = kept
                .iter()
                .filter_map(|(id, crawl)| Some((ended(crawl)?, id)));
            let oldest = oldest.min().map(|(_, id)| id.clone());
            let oldest = oldest.ok_or_else(|| Failure {
                status: 429,
                ..Failure::busy("Eight crawls are under way. Cancel one first")
            })?;
            kept.remove(&oldest);
        }
        kept.insert(id, crawl.clone());
        drop(kept);
        let summary = crawl.summary();
        let (io, gate) = (io.clone(), gate.clone());
        std::thread::spawn(move || crawl.run(&io, &gate));
        Ok(summary)
    }

    /// How many go on.
    pub fn count(&self) -> usize {
        lock(&self.0).values().filter(|crawl| !crawl.over()).count()
    }

    pub fn list(&self) -> Value {
        let mut list: Vec<Value> = lock(&self.0).values().map(|c| c.summary()).collect();
        list.sort_by_key(|crawl| crawl["id"].to_string());
        json!({ "crawls": list })
    }

    /// How a crawl is going, and its results from `offset` on.
    pub fn show(&self, id: &str, offset: usize, limit: usize) -> Option<Value> {
        let crawl = lock(&self.0).get(id)?.clone();
        let mut summary = crawl.summary();
        let state = lock(&crawl.state);
        let (mut results, mut bytes) = (Vec::new(), 0);
        for result in state.results.iter().skip(offset).take(limit) {
            bytes += result.to_string().len();
            if bytes > MAX_ANSWER && !results.is_empty() {
                break;
            }
            results.push(result.clone());
        }
        let next = offset + results.len();
        // While it goes on, there may be more where this ended.
        let more = next < state.results.len() || state.ended.is_none();
        summary["next"] = more.then_some(next).into();
        summary["results"] = Value::Array(results);
        Some(summary)
    }

    /// Stop a crawl that goes on, and forget one that is over.
    pub fn cancel(&self, id: &str) -> Option<Value> {
        let mut kept = lock(&self.0);
        let crawl = kept.get(id)?.clone();
        if crawl.over() {
            kept.remove(id);
            return Some(json!({"id":id,"status":"deleted"}));
        }
        drop(kept);
        crawl.end("cancelled");
        Some(crawl.summary())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sitemaps_are_read_whatever_wraps_their_addresses() {
        let (urls, more) = listed(
            "<urlset><url><loc> https://a.test/?x=1&amp;y=2 </loc><image:loc>no</image:loc></url>\
             <url><loc><![CDATA[https://a.test/b]]></loc></url></urlset>",
        );
        assert_eq!(urls, ["https://a.test/?x=1&y=2", "https://a.test/b"]);
        assert!(!more);
        assert!(listed("<sitemapindex><sitemap><loc>https://a.test/1.xml</loc>").1);
    }

    #[test]
    fn a_site_is_its_host_and_what_was_asked_for() {
        let start = plain("https://www.a.test/docs#top").unwrap();
        assert_eq!(start.as_str(), "https://www.a.test/docs");
        let mut ask = Ask {
            include: vec!["/docs*".into()],
            exclude: vec!["*print=1*".into()],
            ..Ask::default()
        };
        let wants = |ask: &Ask, url: &str| ask.wants(&start, &Url::parse(url).unwrap());
        assert!(wants(&ask, "https://a.test/docs/one"));
        assert!(wants(&ask, "http://www.a.test/docs?x=1"));
        for other in [
            "https://a.test/blog",
            "https://a.test/docs?print=1",
            "https://a.test:8443/docs",
            "https://b.a.test/docs",
            "https://nota.test/docs",
        ] {
            assert!(!wants(&ask, other), "{other}");
        }
        ask.subdomains = true;
        assert!(wants(&ask, "https://b.a.test/docs"));
        assert!(!wants(&ask, "https://nota.test/docs"));
    }
}
