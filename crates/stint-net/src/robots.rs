//! `robots.txt`, as the robots exclusion protocol has it (RFC 9309): what
//! a host lets a crawler ask for, and how long it asks to wait between asks.

use std::time::Duration;

use url::Url;

/// The most of a `robots.txt` that is read, as the protocol has it.
pub(crate) const MAX_BYTES: usize = 500 * 1024;

/// What stands for "anything" in a pattern once it is normalized, where
/// no octet of a path can be: a path's own `*` is percent-encoded.
const ANY: u8 = 0;

/// What one host's `robots.txt` says to one crawler.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rules {
    /// Every rule of the groups that are the crawler's, read as one group.
    rules: Vec<Rule>,
    /// The least time between two requests, as `Crawl-delay` asks. The
    /// longest one named, where several are.
    crawl_delay: Option<Duration>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Rule {
    allows: bool,
    /// What makes the rule the more specific: how many octets it names.
    length: usize,
    /// What the path must match from its start.
    pattern: Vec<u8>,
    /// Whether the match has to reach the end of the path.
    ends: bool,
}

/// One group of the file: who it is for, and what it says.
#[derive(Debug, Default)]
struct Group {
    for_crawlers: Vec<String>,
    started: bool,
    rules: Vec<Rule>,
    crawl_delay: Option<Duration>,
}

impl Rules {
    /// The rules for a crawler whose product token is `product` in `text`:
    /// of the groups that name it, or, when none does, of those that name
    /// every crawler with `*`, as one group (RFC 9309, §2.2.1).
    pub fn parse(text: &str, product: &str) -> Self {
        let groups = read(text);
        let product = product.trim().to_ascii_lowercase();
        let everyone = |group: &&Group| group.for_crawlers.iter().any(|crawler| crawler == "*");
        let named = |group: &&Group| {
            !product.is_empty()
                && group
                    .for_crawlers
                    .iter()
                    .any(|crawler| crawler.contains(&product))
        };
        // A crawler with a group of its own is under that one, and not
        // under the one for every crawler.
        let any_named = groups.iter().any(|group| named(&group));
        let chosen: Vec<&Group> = if any_named {
            groups.iter().filter(named).collect()
        } else {
            groups.iter().filter(everyone).collect()
        };
        let (mut rules, mut crawl_delay) = (Vec::new(), None);
        for group in chosen {
            rules.extend(group.rules.iter().cloned());
            if let Some(delay) = group.crawl_delay {
                crawl_delay = Some(crawl_delay.map_or(delay, |had: Duration| had.max(delay)));
            }
        }
        Self { rules, crawl_delay }
    }

    /// Nothing is refused, as when a host has no `robots.txt`.
    pub fn everything() -> Self {
        Self::default()
    }

    /// Everything is refused, as when a host's `robots.txt` cannot be had.
    pub fn nothing() -> Self {
        Self {
            rules: vec![Rule::new(false, "/")],
            crawl_delay: None,
        }
    }

    /// Whether the host lets `url` be asked for: the most specific rule the
    /// path matches says, and one that allows wins a tie. What no rule
    /// matches is allowed.
    pub fn allows(&self, url: &Url) -> bool {
        let mut path = url.path().to_owned();
        if let Some(query) = url.query() {
            path.push('?');
            path.push_str(query);
        }
        let path = normalize(&path);
        let best = self
            .rules
            .iter()
            .filter(|rule| matches(&rule.pattern, rule.ends, &path))
            .max_by_key(|rule| (rule.length, rule.allows));
        best.is_none_or(|rule| rule.allows)
    }

    /// The least time between two requests the host asks for.
    pub fn crawl_delay(&self) -> Option<Duration> {
        self.crawl_delay
    }
}

impl Rule {
    fn new(allows: bool, value: &str) -> Self {
        // A `$` at the very end is the end of the path; anywhere else, and
        // one that was percent-encoded, it is an octet like any other. So
        // with `*`: written, it is anything; percent-encoded, an octet.
        let ends = value.ends_with('$');
        let value = value.strip_suffix('$').unwrap_or(value);
        let pattern: Vec<u8> = value
            .split('*')
            .map(normalize)
            .collect::<Vec<_>>()
            .join(&[ANY][..]);
        let length = pattern.iter().filter(|octet| **octet != ANY).count();
        Self {
            allows,
            length,
            pattern,
            ends,
        }
    }
}

/// The groups of a file, in order, each with the rules that are its own.
fn read(text: &str) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    for line in text.lines() {
        // A comment runs to the end of the line.
        let line = line.split('#').next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim().to_ascii_lowercase();
        let value = value.trim();
        match name.as_str() {
            "user-agent" => {
                // Names one after the other are one group's; one after a
                // rule starts another group.
                if groups.last().is_none_or(|group| group.started) {
                    groups.push(Group::default());
                }
                groups
                    .last_mut()
                    .expect("just pushed")
                    .for_crawlers
                    .push(value.to_ascii_lowercase());
            }
            "allow" | "disallow" | "crawl-delay" => {
                let Some(group) = groups.last_mut() else {
                    // A rule before any crawler is named is nobody's.
                    continue;
                };
                group.started = true;
                match name.as_str() {
                    // One that says nothing says nothing.
                    "allow" | "disallow" if value.is_empty() => {}
                    "allow" | "disallow" => {
                        group.rules.push(Rule::new(name == "allow", value));
                    }
                    _ => {
                        if let Some(seconds) = value
                            .parse::<f32>()
                            .ok()
                            .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
                        {
                            let delay =
                                Duration::try_from_secs_f32(seconds).unwrap_or(Duration::MAX);
                            group.crawl_delay =
                                Some(group.crawl_delay.map_or(delay, |had| had.max(delay)));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    groups
}

/// The path as it is compared (RFC 9309, §2.2.2): every octet that is not
/// unreserved percent-encoded, except `/` and `?`, which are what a pattern
/// is written with, and every percent-encoded octet that is unreserved
/// written as itself.
pub(crate) fn normalize(text: &str) -> Vec<u8> {
    let unreserved = |octet: u8| octet.is_ascii_alphanumeric() || b"-._~".contains(&octet);
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let octet = bytes[at];
        if unreserved(octet) || octet == b'/' || octet == b'?' {
            out.push(octet);
            at += 1;
        } else if octet == b'%'
            && let Some(encoded) = bytes.get(at + 1..at + 3)
            && let Ok(encoded) = std::str::from_utf8(encoded)
            && let Ok(decoded) = u8::from_str_radix(encoded, 16)
        {
            if unreserved(decoded) {
                out.push(decoded);
            } else {
                out.push(b'%');
                out.extend(encoded.bytes().map(|byte| byte.to_ascii_uppercase()));
            }
            at += 3;
        } else {
            out.extend_from_slice(format!("%{octet:02X}").as_bytes());
            at += 1;
        }
    }
    out
}

/// Whether `path` matches `pattern` from its start: [`ANY`] stands for any
/// run of octets, and the match has to reach the end of the path when
/// `ends`.
fn matches(pattern: &[u8], ends: bool, path: &[u8]) -> bool {
    let (mut p, mut t) = (0, 0);
    // The last [`ANY`] gone past, and where in the path it was.
    let (mut star, mut from) = (None, 0);
    while t < path.len() {
        if p == pattern.len() {
            // The pattern is done with: the rest of the path is not its.
            break;
        }
        if pattern[p] == ANY {
            star = Some(p);
            from = t;
            p += 1;
        } else if pattern[p] == path[t] {
            p += 1;
            t += 1;
        } else if let Some(at) = star {
            // The [`ANY`] takes one octet more, and the rest is tried again.
            p = at + 1;
            from += 1;
            t = from;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == ANY {
        p += 1;
    }
    p == pattern.len() && (!ends || t == path.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOST: &str = "https://example.com";

    /// The simple example of the protocol (RFC 9309, §5.1).
    const EXAMPLE: &str = "# robots.txt\n\n\
User-agent: *\n\
Disallow: *.gif$\n\
Disallow: /example/\n\
Allow: /publications/\n\n\
User-agent: foobot\n\
Disallow:/\n\
Allow:/example/page.html\n\
Allow:/example/allowed.gif\n\n\
User-agent: barbot\n\
User-agent: bazbot\n\
Disallow: /example/page.html\n\n\
User-agent: quxbot\n\
EOF\n";

    fn allows(rules: &str, product: &str, path: &str) -> bool {
        Rules::parse(rules, product).allows(&Url::parse(&format!("{HOST}{path}")).expect("a URL"))
    }

    #[test]
    fn the_simple_example_of_the_protocol() {
        // A crawler with a group of its own is under that group alone.
        for (path, allowed) in [
            ("/", false),
            ("/example/page.html", true),
            ("/example/allowed.gif", true),
            ("/example/other.gif", false),
            ("/publications/", false),
        ] {
            assert_eq!(allows(EXAMPLE, "foobot", path), allowed, "{path}");
        }
        // One named with another shares its group.
        for (product, path, allowed) in [
            ("barbot", "/example/page.html", false),
            ("bazbot", "/example/page.html", false),
            ("barbot", "/example/other.html", true),
            ("bazbot", "/picture.gif", true),
        ] {
            assert_eq!(allows(EXAMPLE, product, path), allowed, "{product} {path}");
        }
        // A group with no rules allows everything.
        assert!(allows(EXAMPLE, "quxbot", "/example/page.html"));
        assert!(allows(EXAMPLE, "QuxBot", "/anything.gif"));
        // Everyone else is under the `*` group, which starts anywhere.
        for (path, allowed) in [
            ("/", true),
            ("/example/", false),
            ("/publications/", true),
            ("/publications/paper", true),
            ("/picture.gif", false),
            ("/picture.gif.html", true),
        ] {
            assert_eq!(allows(EXAMPLE, "otherbot", path), allowed, "{path}");
        }
        // The matching of a name is by what it contains.
        assert!(!allows(EXAMPLE, "foo", "/"));
    }

    #[test]
    fn the_most_specific_rule_says() {
        // RFC 9309, §5.2.
        let rules =
            "User-agent: foobot\nAllow: /example/page/\nDisallow: /example/page/disallowed.gif\n";
        assert!(!allows(rules, "foobot", "/example/page/disallowed.gif"));
        assert!(allows(rules, "foobot", "/example/page/allowed.gif"));
        // As long as one another, allowing wins.
        let tie = "User-agent: *\nDisallow: /p\nAllow: /p/\n";
        assert!(!allows(tie, "x", "/p"));
        assert!(allows(tie, "x", "/p/"));
        assert!(allows(tie, "x", "/q"));
        // What says nothing says nothing.
        let empty = "User-agent: *\nDisallow:\nAllow: \n";
        assert!(allows(empty, "x", "/"));
    }

    #[test]
    fn what_is_wild_and_what_is_an_octet() {
        // RFC 9309, §2.2.3: a percent-encoded character in a pattern is
        // that character, not what it would otherwise mean.
        let rules = "User-agent: *\nDisallow: /path/file-with-a-%2A.html\nDisallow: /path/foo-%24\nAllow: /*.gif$\n";
        assert!(!allows(rules, "x", "/path/file-with-a-*.html"));
        assert!(allows(rules, "x", "/path/file-with-a-x.html"));
        assert!(!allows(rules, "x", "/path/foo-$"));
        assert!(allows(rules, "x", "/a.gif/b"));
        // Written, `*` is anything, and `$` the end.
        let wild = "User-agent: *\nDisallow: /a*b$\nDisallow: /*/c\n";
        assert!(!allows(wild, "x", "/a-x-x-b"));
        assert!(allows(wild, "x", "/a-x-x-b/d"));
        assert!(!allows(wild, "x", "/anything/c/d"));
        assert!(allows(wild, "x", "/c"));
        assert!(allows(wild, "x", "/cc"));
    }

    #[test]
    fn paths_are_compared_as_the_protocol_writes_them() {
        // RFC 9309, §2.2.2, Figure 4. Its row for a path that is a whole
        // address is left out: a path is what comes after one, and its `/`
        // and `?` stay, as patterns are written with them.
        for (path, written) in [
            ("/foo/bar?baz=quz", "/foo/bar?baz=quz"),
            ("/foo/bar?baz=", "/foo/bar?baz="),
            ("/foo/bar/\u{30C4}", "/foo/bar/%E3%83%84"),
            ("/foo/bar/%E3%83%84", "/foo/bar/%E3%83%84"),
            ("/foo/bar/%62%61%7A", "/foo/bar/baz"),
        ] {
            assert_eq!(normalize(path), normalize(written), "{path}");
        }
        assert_eq!(normalize("/a%2fb"), b"/a%2Fb".to_vec());
        assert_eq!(normalize("/a b"), b"/a%20b".to_vec());
        assert_eq!(normalize("/100%"), b"/100%25".to_vec());
        // The query is part of what is matched.
        let rules = "User-agent: *\nDisallow: /foo/bar?baz=quz\n";
        assert!(!allows(rules, "x", "/foo/bar?baz=quz"));
        assert!(allows(rules, "x", "/foo/bar?baz=other"));
        // A fragment is never asked for, so it makes no difference.
        assert!(!allows(rules, "x", "/foo/bar?baz=quz#fragment"));
    }

    #[test]
    fn a_host_may_ask_for_a_wait() {
        let rules = "User-agent: *\nDisallow: /private\nCrawl-delay: 2.5\n\nUser-agent: stint\nCrawl-delay: 10\nDisallow: /x\n";
        // A crawler with a group of its own gets that group's wait, and
        // its rules alone.
        let ours = Rules::parse(rules, "stint");
        assert_eq!(ours.crawl_delay(), Some(Duration::from_secs(10)));
        assert!(!ours.allows(&Url::parse(&format!("{HOST}/x")).unwrap()));
        assert!(ours.allows(&Url::parse(&format!("{HOST}/private")).unwrap()));
        let theirs = Rules::parse(rules, "other");
        assert_eq!(theirs.crawl_delay(), Some(Duration::from_millis(2_500)));
        // One that is not a number is not a wait.
        let odd = Rules::parse("User-agent: *\nCrawl-delay: soon\n", "stint");
        assert_eq!(odd.crawl_delay(), None);
    }

    #[test]
    fn everything_and_nothing() {
        assert!(Rules::everything().allows(&Url::parse(&format!("{HOST}/")).unwrap()));
        assert!(!Rules::nothing().allows(&Url::parse(&format!("{HOST}/")).unwrap()));
        // A file that names nobody in particular and refuses nothing.
        assert!(
            Rules::parse("Disallow: /\n", "stint")
                .allows(&Url::parse(&format!("{HOST}/")).unwrap())
        );
    }
}
