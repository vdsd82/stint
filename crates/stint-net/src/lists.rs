//! Lists of what not to load, as ad blockers keep them: the network rules of
//! EasyList and its like, and `hosts` files.
//!
//! Rules that hide elements, and those with options this cannot honor, are
//! left out rather than guessed at.

use std::collections::HashMap;
use std::sync::Arc;

use url::Url;

use crate::Destination;
use crate::request::Request;

/// Rules that are asked about each request. Clones share them.
#[derive(Clone, Debug, Default)]
pub struct Blocklist(Arc<Rules>);

/// Two are the same when they share their rules.
impl PartialEq for Blocklist {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for Blocklist {}

#[derive(Debug, Default)]
struct Rules {
    refuse: Index,
    allow: Index,
    count: usize,
}

/// Rules by something an address has to have for them to match, so that few
/// are looked at for each.
#[derive(Debug, Default)]
struct Index {
    /// By the host they are about, itself or one it is under.
    hosts: HashMap<Box<str>, Vec<Rule>>,
    /// By a word of their pattern.
    words: HashMap<Box<str>, Vec<Rule>>,
    rest: Vec<Rule>,
}

#[derive(Debug)]
struct Rule {
    text: Box<str>,
    /// What the address has to be like, past the host for those by host.
    pattern: Box<str>,
    /// Whether the pattern begins where the address does, and ends there.
    start: bool,
    end: bool,
    /// The kinds of request it is about, a bit for each.
    kinds: u16,
    third_party: Option<bool>,
    /// The pages it is about, and those it is not.
    on: Vec<Box<str>>,
    not_on: Vec<Box<str>>,
}

const SCRIPT: u16 = 1;
const STYLE: u16 = 2;
const IMAGE: u16 = 4;
const FONT: u16 = 8;
const FETCH: u16 = 16;
const FRAME: u16 = 32;
const OTHER: u16 = 64;
const DOCUMENT: u16 = 128;
/// What a rule is about that does not say: everything but a page itself.
const USUAL: u16 = DOCUMENT - 1;

fn kind(destination: Destination) -> u16 {
    match destination {
        Destination::Document => DOCUMENT,
        Destination::Iframe => FRAME,
        Destination::Script => SCRIPT,
        Destination::Style => STYLE,
        Destination::Image => IMAGE,
        Destination::Font => FONT,
        Destination::Xhr | Destination::Fetch => FETCH,
        Destination::Other => OTHER,
    }
}

fn kind_named(name: &str) -> Option<u16> {
    Some(match name {
        "script" => SCRIPT,
        "stylesheet" | "css" => STYLE,
        "image" => IMAGE,
        "font" => FONT,
        "xmlhttprequest" | "xhr" => FETCH,
        "subdocument" | "frame" => FRAME,
        "other" | "ping" | "media" | "object" | "websocket" | "beacon" => OTHER,
        "document" | "doc" => DOCUMENT,
        "all" => USUAL | DOCUMENT,
        _ => return None,
    })
}

/// Whether `host` is `domain`, or under it.
fn under(host: &str, domain: &str) -> bool {
    host.strip_suffix(domain)
        .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
}

/// Roughly the part of a host its owner registered: two labels, or three
/// where a country's second level is a short one, as in `example.co.uk`.
fn site(host: &str) -> &str {
    if host.parse::<std::net::IpAddr>().is_ok() {
        return host;
    }
    let mut dots = host.rmatch_indices('.').map(|(at, _)| at);
    let (Some(last), Some(second)) = (dots.next(), dots.next()) else {
        return host;
    };
    if host.len() - last == 3 && last - second <= 4 {
        return dots.next().map_or(host, |third| &host[third + 1..]);
    }
    &host[second + 1..]
}

/// A name that a list may give for a host.
fn is_host(text: &str) -> bool {
    text.contains('.')
        && !text.starts_with('.')
        && text
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
}

/// Whether `text` is as `pattern` says from its start: `*` stands for
/// anything, and `^` for what separates the parts of an address, or its end.
fn fits(pattern: &[u8], text: &[u8], to_end: bool) -> bool {
    let separates = |c: u8| !(c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.' | b'%'));
    let (mut p, mut t) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    loop {
        let matched = match pattern.get(p) {
            None if !to_end || t == text.len() => return true,
            None => false,
            Some(b'*') => {
                star = Some((p + 1, t));
                p += 1;
                continue;
            }
            Some(b'^') if t == text.len() => {
                return pattern[p + 1..].iter().all(|c| matches!(c, b'*' | b'^'));
            }
            Some(b'^') => separates(text[t]),
            Some(c) => text.get(t) == Some(c),
        };
        if matched {
            p += 1;
            t += 1;
        } else if let Some((after, taken)) = star
            && taken < text.len()
        {
            star = Some((after, taken + 1));
            (p, t) = (after, taken + 1);
        } else {
            return false;
        }
    }
}

/// The words of an address or a pattern, and whether each stands alone.
fn words(text: &str) -> impl Iterator<Item = (&str, bool)> {
    let bytes = text.as_bytes();
    let mut at = 0;
    std::iter::from_fn(move || {
        while at < bytes.len() && !bytes[at].is_ascii_alphanumeric() {
            at += 1;
        }
        let from = at;
        while at < bytes.len() && bytes[at].is_ascii_alphanumeric() {
            at += 1;
        }
        // Next to a `*` or an end, it may be part of a longer word.
        let alone = from > 0 && bytes[from - 1] != b'*' && at < bytes.len() && bytes[at] != b'*';
        (from < at).then(|| (&text[from..at], alone))
    })
}

impl Index {
    fn add(&mut self, host: Option<&str>, rule: Rule) {
        if let Some(host) = host {
            self.hosts.entry(host.into()).or_default().push(rule);
            return;
        }
        let common = ["http", "https", "www", "com"];
        let word = words(&rule.pattern)
            .filter(|(word, alone)| *alone && word.len() > 2 && !common.contains(word))
            .max_by_key(|(word, _)| word.len())
            .map(|(word, _)| Box::from(word));
        match word {
            Some(word) => self.words.entry(word).or_default().push(rule),
            None => self.rest.push(rule),
        }
    }

    fn find(&self, asked: &Asked<'_>) -> Option<&Rule> {
        let mut host = asked.host;
        loop {
            // Past this host, wherever it stands in the address.
            let after = &asked.url[asked.host_end..];
            let mut rules = self.hosts.get(host).into_iter().flatten();
            if let Some(rule) = rules.find(|rule| {
                rule.concerns(asked) && fits(rule.pattern.as_bytes(), after.as_bytes(), rule.end)
            }) {
                return Some(rule);
            }
            let Some((_, parent)) = host.split_once('.') else {
                break;
            };
            host = parent;
        }
        words(asked.url)
            .filter_map(|(word, _)| self.words.get(word))
            .flatten()
            .chain(&self.rest)
            .find(|rule| rule.concerns(asked) && rule.found_in(asked.url))
    }
}

/// What the rules are asked about.
struct Asked<'a> {
    /// The address, in lower case, with its host and where that ends.
    url: &'a str,
    host: &'a str,
    host_end: usize,
    kind: u16,
    /// The host of the page that asks.
    page: &'a str,
}

impl Rule {
    fn concerns(&self, asked: &Asked<'_>) -> bool {
        self.kinds & asked.kind != 0
            && self
                .third_party
                .is_none_or(|third| third == (site(asked.host) != site(asked.page)))
            && (self.on.is_empty() || self.on.iter().any(|domain| under(asked.page, domain)))
            && !self.not_on.iter().any(|domain| under(asked.page, domain))
    }

    fn found_in(&self, url: &str) -> bool {
        let (pattern, url) = (self.pattern.as_bytes(), url.as_bytes());
        if self.start {
            return fits(pattern, url, self.end);
        }
        (0..=url.len()).any(|from| fits(pattern, &url[from..], self.end))
    }

    /// The rule a line has, with the host it is about, if it is one.
    fn parse(line: &str) -> Option<(Option<String>, Self)> {
        let (mut pattern, options) = match line.rfind('$') {
            Some(at) if !line[at + 1..].contains('/') => (&line[..at], &line[at + 1..]),
            _ => (line, ""),
        };
        let mut rule = Self {
            text: line.into(),
            pattern: "".into(),
            start: false,
            end: false,
            kinds: 0,
            third_party: None,
            on: Vec::new(),
            not_on: Vec::new(),
        };
        let mut without = 0;
        for option in options.split(',').filter(|option| !option.is_empty()) {
            let (no, name) = match option.strip_prefix('~') {
                Some(name) => (true, name),
                None => (false, option),
            };
            match name {
                "third-party" | "3p" => rule.third_party = Some(!no),
                "first-party" | "1p" => rule.third_party = Some(no),
                "important" | "match-case" => {}
                _ if name.starts_with("domain=") => {
                    for domain in name["domain=".len()..].split('|') {
                        match domain.strip_prefix('~') {
                            Some(domain) => rule.not_on.push(domain.into()),
                            None => rule.on.push(domain.into()),
                        }
                    }
                }
                _ => match kind_named(name)? {
                    kind if no => without |= kind,
                    kind => rule.kinds |= kind,
                },
            }
        }
        if rule.kinds == 0 {
            rule.kinds = USUAL & !without;
        }
        // One written as a regular expression.
        if pattern.len() > 1 && pattern.starts_with('/') && pattern.ends_with('/') {
            return None;
        }
        if let Some(rest) = pattern.strip_suffix('|') {
            (pattern, rule.end) = (rest, true);
        }
        let mut host = None;
        if let Some(rest) = pattern.strip_prefix("||") {
            let end = rest.find(['/', '^', '*', ':', '?']).unwrap_or(rest.len());
            // Cut off within a name, it is about any host that begins so.
            if !is_host(&rest[..end]) || rest[end..].starts_with('*') || end == rest.len() {
                rule.pattern = rest.into();
                if end != rest.len() || !is_host(rest) {
                    return None;
                }
                rule.pattern = "^".into();
            } else {
                rule.pattern = rest[end..].into();
            }
            host = Some(rest[..end].to_owned());
        } else {
            if let Some(rest) = pattern.strip_prefix('|') {
                (pattern, rule.start) = (rest, true);
            }
            // One that says nothing would refuse everything.
            if pattern.trim_matches(['*', '^']).len() < 3 && rule.on.is_empty() {
                return None;
            }
            rule.pattern = pattern.into();
        }
        Some((host, rule))
    }
}

impl Blocklist {
    /// Read lists, one rule to a line.
    pub fn parse<'a>(lists: impl IntoIterator<Item = &'a str>) -> Self {
        let mut rules = Rules::default();
        for line in lists.into_iter().flat_map(str::lines) {
            let line = line.trim();
            if line.is_empty()
                || line.starts_with(['!', '[', '#'])
                || ["##", "#@#", "#?#", "#$#", "#%#"]
                    .iter()
                    .any(|mark| line.contains(mark))
            {
                continue;
            }
            let line = line.to_ascii_lowercase();
            // A line of a `hosts` file: an address, then the names it is for.
            let mut parts = line.split_whitespace();
            if let (Some("0.0.0.0" | "127.0.0.1" | "::" | "::1"), Some(_)) =
                (parts.next(), parts.clone().next())
            {
                for name in parts.take_while(|name| !name.starts_with('#')) {
                    if is_host(name)
                        && name != "0.0.0.0"
                        && let Some((host, rule)) = Rule::parse(&format!("||{name}^"))
                    {
                        rules.refuse.add(host.as_deref(), rule);
                        rules.count += 1;
                    }
                }
                continue;
            }
            let (index, text) = match line.strip_prefix("@@") {
                Some(text) => (&mut rules.allow, text),
                None => (&mut rules.refuse, line.as_str()),
            };
            // A bare name is a host in lists of nothing else.
            let whole = is_host(text).then(|| format!("||{text}^"));
            if let Some((host, rule)) = Rule::parse(whole.as_deref().unwrap_or(text)) {
                index.add(host.as_deref(), rule);
                rules.count += 1;
            }
        }
        Self(Arc::new(rules))
    }

    /// How many rules there are.
    pub fn len(&self) -> usize {
        self.0.count
    }

    pub fn is_empty(&self) -> bool {
        self.0.count == 0
    }

    /// The rule that refuses a request, if one does and none allows it.
    pub fn refuses(&self, request: &Request) -> Option<&str> {
        if self.is_empty() {
            return None;
        }
        let url = Url::parse(request.url()).ok()?;
        let host_end = url[..url::Position::AfterHost].len();
        let host = url.host_str()?.to_ascii_lowercase();
        let page = request.referrer().and_then(|page| Url::parse(page).ok());
        let page = page.as_ref().and_then(Url::host_str).unwrap_or(&host);
        let lower = url.as_str().to_ascii_lowercase();
        let asked = Asked {
            url: &lower,
            host: &host,
            host_end,
            kind: kind(request.destination()),
            page: &page.to_ascii_lowercase(),
        };
        let rule = self.0.refuse.find(&asked)?;
        self.0.allow.find(&asked).is_none().then_some(&*rule.text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "[Adblock Plus 2.0]\n! a comment\n||ads.example^\n||cdn.test/banner/*.gif$image\n\
        /pixel.\n|https://track.test/|\n||social.test^$third-party\n&ad_box_\n\
        ||only.test^$script,domain=news.test|~sport.news.test\n@@||ads.example/allowed.js\n\
        example.com##.ad\n/ba[dn]+er/\n||odd.test^$redirect=noop\n-advert-$~script\n";

    fn refused(list: &Blocklist, url: &str, kind: Destination, page: &str) -> bool {
        let request = Request::new(url, kind).with_referrer(page);
        list.refuses(&request).is_some()
    }

    #[test]
    fn rules_of_an_ad_blocker_refuse_what_they_name() {
        let list = Blocklist::parse([LIST]);
        assert_eq!(list.len(), 9);
        let page = "https://news.test/";
        use Destination::{Document, Image, Script};
        for (url, kind) in [
            ("https://ads.example/x.js", Script),
            ("https://a.b.ads.example:8080/", Script),
            ("https://cdn.test/banner/1/a.gif", Image),
            ("https://any.test/pixel.gif?x", Image),
            ("https://track.test/", Script),
            ("https://social.test/like", Script),
            ("https://any.test/?x&ad_box_=1", Script),
            ("https://only.test/x", Script),
            ("https://any.test/a-advert-b", Image),
        ] {
            assert!(refused(&list, url, kind, page), "{url}");
        }
        for (url, kind, page) in [
            ("https://ads.example/allowed.js", Script, page),
            ("https://ads.example/", Document, page),
            ("https://notads.example/", Script, page),
            ("https://ads.example.org/", Script, page),
            ("https://cdn.test/banner/a.gif", Script, page),
            ("https://track.test/more", Script, page),
            (
                "https://social.test/like",
                Script,
                "https://www.social.test/",
            ),
            ("https://only.test/x", Script, "https://sport.news.test/"),
            ("https://only.test/x", Script, "https://other.test/"),
            ("https://any.test/a-advert-b", Script, page),
            ("https://odd.test/", Script, page),
            ("https://any.test/banner", Script, page),
        ] {
            assert!(!refused(&list, url, kind, page), "{url} on {page}");
        }
    }

    #[test]
    fn hosts_files_and_bare_names_are_lists_too() {
        let list =
            Blocklist::parse(["127.0.0.1 localhost\n0.0.0.0 ads.test more.test # both\nbare.test"]);
        assert_eq!(list.len(), 3);
        for host in ["ads.test", "x.more.test", "bare.test"] {
            let url = format!("https://{host}/a");
            assert!(
                refused(&list, &url, Destination::Script, "https://a.test/"),
                "{url}"
            );
        }
        assert!(!refused(
            &list,
            "http://localhost/",
            Destination::Script,
            "http://localhost/"
        ));
    }

    #[test]
    fn a_site_is_what_its_owner_registered() {
        for (host, is) in [
            ("a.b.example.com", "example.com"),
            ("example.com", "example.com"),
            ("www.example.co.uk", "example.co.uk"),
            ("localhost", "localhost"),
            ("10.0.0.1", "10.0.0.1"),
        ] {
            assert_eq!(site(host), is);
        }
    }
}
