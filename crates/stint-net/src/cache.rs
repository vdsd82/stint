//! The HTTP cache of a session: answers kept, and served again as long as
//! their headers say they are fresh, as HTTP caching has it (RFC 9111).
//! Clones share what is kept, which lives in memory, and on disk where the
//! session has a directory for it.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use crate::request::Request;

use bytes::Bytes;

use crate::date;
use crate::disk::Disk;
use crate::request::Credentials;
use crate::response::{Head, Response};

/// Entries kept at most; the least recently used goes first.
const MAX_ENTRIES: usize = 128;
/// Bytes of bodies kept at most, all entries together.
const MAX_BYTES: usize = 16 << 20;
/// The largest body kept: a larger one streams, and is asked for again.
pub(crate) const MAX_ENTRY: usize = 4 << 20;
/// A guess at most, for an answer that says when it changed but not how
/// long it keeps: a tenth of its age, as browsers guess, and never more
/// than a day.
const MAX_GUESS: Duration = Duration::from_secs(86_400);

/// The statuses an answer may be kept in by default, when it says nothing
/// of whether to (RFC 9111, §3).
const KEPT_BY_DEFAULT: &[u16] = &[200, 203, 204, 206, 300, 301, 308, 404, 405, 410, 414, 501];

/// The cache of a session. Clones share it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Cache(Arc<Mutex<Kept>>);

#[derive(Debug, Default)]
struct Kept {
    entries: HashMap<Key, Entry>,
    bytes: usize,
    /// Where they are kept from one run to the next, if anywhere.
    disk: Option<Disk>,
}

/// What an answer is kept under: where it came from, and whether it was
/// asked for with the session's cookies.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Key {
    pub(crate) url: String,
    pub(crate) credentials: Credentials,
}

#[derive(Clone, Debug)]
pub(crate) struct Entry {
    pub(crate) head: Head,
    pub(crate) body: Bytes,
    /// Until when it may be served without asking, and for how long it
    /// kept when it came.
    pub(crate) fresh_until: Instant,
    pub(crate) keeps: Duration,
    /// With what it may be asked about, once it is stale.
    pub(crate) etag: Option<String>,
    pub(crate) modified: Option<String>,
    /// The request headers the answer varies on, with the values it was
    /// asked for.
    pub(crate) varies: Vec<(String, String)>,
    /// When it was last served.
    pub(crate) used: Instant,
}

/// What an answer's headers say of keeping it.
#[derive(Debug, PartialEq, Eq)]
struct Policy {
    storable: bool,
    /// How long from `now` it may be served without asking.
    keeps: Duration,
    etag: Option<String>,
    modified: Option<String>,
    varies: Vec<String>,
}

/// The directives of a `Cache-Control`, by lower-cased name, with their
/// values when they have one.
fn control(headers: &[(String, String)]) -> Vec<(String, Option<String>)> {
    headers
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("cache-control"))
        .flat_map(|(_, value)| value.split(','))
        .filter_map(|directive| {
            let directive = directive.trim();
            (!directive.is_empty()).then(|| {
                let (name, value) = directive.split_once('=').unwrap_or((directive, ""));
                (
                    name.trim().to_ascii_lowercase(),
                    Some(value.trim().trim_matches('"'))
                        .filter(|value| !value.is_empty())
                        .map(str::to_owned),
                )
            })
        })
        .collect()
}

/// What the headers of an answer got at `now` say of keeping it.
fn policy(head: &Head, now: SystemTime) -> Policy {
    let control = control(&head.headers);
    let flag = |name: &str| control.iter().any(|(key, _)| key == name);
    let max_age = control.iter().find_map(|(key, value)| {
        (key == "max-age")
            .then_some(value.as_ref())
            .flatten()
            .and_then(|value| value.parse::<u64>().ok())
    });
    // How old the answer was when it left the server, and how long it was
    // on the way: a `Date` ahead of now is a clock to trust no further.
    let sent_at = head.header("date").and_then(date::parse).unwrap_or(now);
    let age = Duration::from_secs(
        head.header("age")
            .and_then(|age| age.trim().parse::<u64>().ok())
            .unwrap_or(0),
    ) + now.duration_since(sent_at).unwrap_or_default();
    let varies: Vec<String> = head
        .headers
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("vary"))
        .flat_map(|(_, value)| value.split(','))
        .map(|field| field.trim().to_ascii_lowercase())
        .filter(|field| !field.is_empty())
        .collect();
    let etag = head
        .header("etag")
        .filter(|etag| !etag.trim().is_empty())
        .map(str::to_owned);
    let modified = head
        .header("last-modified")
        .filter(|modified| date::parse(modified).is_some())
        .map(str::to_owned);
    let by_default = KEPT_BY_DEFAULT.contains(&head.status);
    let says = max_age.is_some()
        || ["public", "must-revalidate", "proxy-revalidate", "s-maxage"]
            .iter()
            .any(|name| flag(name))
        || head
            .header("expires")
            .is_some_and(|value| date::parse(value).is_some());
    let storable =
        !flag("no-store") && !varies.iter().any(|field| field == "*") && (says || by_default);
    let keeps = if let Some(seconds) = max_age {
        Duration::from_secs(seconds)
    } else if flag("no-cache") {
        Duration::ZERO
    } else if let Some(expires) = head.header("expires").and_then(date::parse) {
        expires.duration_since(sent_at).unwrap_or_default()
    } else if let (Some(changed), true) = (
        head.header("last-modified").and_then(date::parse),
        by_default,
    ) {
        // As a browser guesses: a tenth of the time since it last changed.
        (sent_at.duration_since(changed).unwrap_or_default() / 10).min(MAX_GUESS)
    } else {
        Duration::ZERO
    };
    let keeps = keeps.saturating_sub(age);
    // An answer that keeps for no time, and cannot be asked about, is not
    // worth keeping.
    let storable = storable && (keeps > Duration::ZERO || etag.is_some() || modified.is_some());
    Policy {
        storable,
        keeps,
        etag,
        modified,
        varies,
    }
}

/// Whether the request says, in its own `Cache-Control`, that the server
/// must be asked.
fn insists(sent: &[(String, String)]) -> bool {
    control(sent).iter().any(|(name, value)| {
        name == "no-store"
            || name == "no-cache"
            || (name == "max-age" && value.as_deref() == Some("0"))
    })
}

/// The values of the headers an answer varies on, as the request had them.
fn asked_for(varies: &[String], sent: &[(String, String)]) -> Vec<(String, String)> {
    varies
        .iter()
        .map(|field| {
            let value = sent
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(field))
                .map(|(_, value)| value.clone());
            (field.clone(), value.unwrap_or_default())
        })
        .collect()
}

/// Whether the answer was asked for the way this request asks.
fn varies_alike(entry: &Entry, sent: &[(String, String)]) -> bool {
    entry.varies.iter().all(|(field, value)| {
        sent.iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(field))
            .map(|(_, asked)| asked)
            == Some(value)
    })
}

/// Whether an answer may be kept where other sessions find it: one that was
/// not made for whoever asked, as a shared cache has it (RFC 9111, §3).
/// `known` says whether the server was sent cookies.
fn for_anyone(entry: &Entry, sent: &[(String, String)], known: bool) -> bool {
    let control = control(&entry.head.headers);
    let flag = |wanted: &str| control.iter().any(|(name, _)| name == wanted);
    let personal = |name: &str| {
        name.eq_ignore_ascii_case("authorization") || name.eq_ignore_ascii_case("cookie")
    };
    !flag("private")
        && (!known || flag("public"))
        && entry.head.header("set-cookie").is_none()
        && !entry.varies.iter().any(|(name, _)| personal(name))
        && !sent.iter().any(|(name, _)| personal(name))
}

impl Kept {
    /// Keep an entry, and let go of the least used ones past the limits.
    fn put(&mut self, key: Key, entry: Entry) {
        self.bytes += entry.body.len();
        if let Some(old) = self.entries.insert(key, entry) {
            self.bytes -= old.body.len();
        }
        while self.entries.len() > MAX_ENTRIES || self.bytes > MAX_BYTES {
            let oldest = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.used)
                .map(|(key, _)| key.clone());
            let Some(oldest) = oldest else {
                break;
            };
            if let Some(old) = self.entries.remove(&oldest) {
                self.bytes -= old.body.len();
            }
        }
    }
}

impl Cache {
    /// A cache that also keeps what it may in this directory.
    pub(crate) fn at(dir: Option<PathBuf>) -> Self {
        Self(Arc::new(Mutex::new(Kept {
            disk: dir.and_then(Disk::open),
            ..Kept::default()
        })))
    }

    /// Whether a request may be answered from the cache at all: a GET that
    /// does not insist on asking.
    fn may_answer(request: &Request, sent: &[(String, String)]) -> bool {
        request.method() == "GET" && request.body().is_none() && !insists(sent)
    }

    /// Whether an answer with this head to this request would be kept: for
    /// knowing, before its body comes, whether to keep what is read.
    pub(crate) fn would_keep(&self, request: &Request, head: &Head) -> bool {
        Self::may_answer(request, &[]) && policy(head, SystemTime::now()).storable
    }

    /// How many answers are kept.
    pub(crate) fn len(&self) -> usize {
        self.lock().entries.len()
    }

    /// A fresh answer to `request`, if one is kept that varies on nothing
    /// the request says differently.
    pub(crate) fn fresh(
        &self,
        request: &Request,
        sent: &[(String, String)],
        now: Instant,
    ) -> Option<Response> {
        if !Self::may_answer(request, sent) {
            return None;
        }
        let mut kept = self.lock();
        let key = Key::of(request);
        if !kept.entries.contains_key(&key)
            && let Some(entry) = kept.disk.as_ref().and_then(|disk| disk.read(&key, now))
        {
            kept.put(key.clone(), entry);
        }
        let entry = kept
            .entries
            .get_mut(&key)
            .filter(|entry| entry.fresh_until > now && varies_alike(entry, sent))?;
        entry.used = now;
        Some(Response::from_kept(entry.head.clone(), entry.body.clone()))
    }

    /// The answer kept for `request` when it is not fresh, with what to ask
    /// the server with to check it. `None` when none is kept, or none can
    /// be checked: an answer without an `ETag` or a `Last-Modified` is
    /// dropped when it goes stale.
    pub(crate) fn to_check(
        &self,
        request: &Request,
        sent: &[(String, String)],
    ) -> Option<Vec<(String, String)>> {
        if !Self::may_answer(request, sent) {
            return None;
        }
        let mut kept = self.lock();
        let key = Key::of(request);
        kept.entries
            .get_mut(&key)
            .filter(|entry| varies_alike(entry, sent))?;
        let entry = &kept.entries[&key];
        match (&entry.etag, &entry.modified) {
            (Some(etag), _) => Some(vec![("if-none-match".to_owned(), etag.clone())]),
            (None, Some(modified)) => {
                Some(vec![("if-modified-since".to_owned(), modified.clone())])
            }
            (None, None) => {
                kept.entries.remove(&key);
                None
            }
        }
    }

    /// Keep an answer got at `now`, if its headers say so.
    pub(crate) fn keep(
        &self,
        request: &Request,
        head: Head,
        body: Bytes,
        sent: &[(String, String)],
        known: bool,
        now: SystemTime,
    ) {
        if !Self::may_answer(request, sent) || body.len() > MAX_ENTRY {
            return;
        }
        let policy = policy(&head, now);
        if !policy.storable {
            return;
        }
        let mut head = head;
        // The body as it was read: decoded, and as long as it is.
        head.set_header("content-length", body.len().to_string());
        head.headers
            .retain(|(name, _)| !name.eq_ignore_ascii_case("content-encoding"));
        let key = Key::of(request);
        let entry = Entry {
            head,
            body: body.clone(),
            fresh_until: Instant::now() + policy.keeps,
            keeps: policy.keeps,
            etag: policy.etag,
            modified: policy.modified,
            varies: asked_for(&policy.varies, sent),
            used: Instant::now(),
        };
        let mut kept = self.lock();
        if let Some(disk) = &kept.disk
            && for_anyone(&entry, sent, known)
        {
            disk.write(&key, &entry, now + policy.keeps);
        }
        kept.put(key, entry);
    }

    /// The server says the answer kept for `request` is the one it would
    /// give: it keeps from now, as if it had just come.
    pub(crate) fn confirmed(
        &self,
        request: &Request,
        sent: &[(String, String)],
    ) -> Option<Response> {
        let key = Key::of(request);
        let mut kept = self.lock();
        let entry = kept
            .entries
            .get_mut(&key)
            .filter(|entry| varies_alike(entry, sent))?;
        entry.fresh_until = Instant::now() + entry.keeps;
        let renewed = entry.clone();
        let mut head = entry.head.clone();
        head.set_header("age", "0");
        entry.used = Instant::now();
        let body = entry.body.clone();
        if let Some(disk) = kept.disk.as_ref().filter(|disk| disk.has(&key)) {
            disk.write(&key, &renewed, SystemTime::now() + renewed.keeps);
        }
        Some(Response::from_kept(head, body))
    }

    /// Drop what is kept for the address: a request that may change the
    /// resource is on its way.
    pub(crate) fn forget(&self, url: &str) {
        let mut kept = self.lock();
        if let Some(disk) = &kept.disk {
            disk.forget(url);
        }
        let mut removed = 0;
        kept.entries.retain(|key, entry| {
            if key.url == url {
                removed += entry.body.len();
                false
            } else {
                true
            }
        });
        kept.bytes -= removed;
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Kept> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Key {
    fn of(request: &Request) -> Self {
        Self {
            url: request.url().to_owned(),
            credentials: request.credentials(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::UNIX_EPOCH;

    use crate::Destination;

    /// The months, as an HTTP date writes them.
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];

    const URL: &str = "https://cache.test/page";

    fn head(status: u16, headers: &[(&str, &str)]) -> Head {
        Head {
            status,
            headers: headers
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect(),
            url: URL.to_owned(),
            http_version: "1.1",
        }
    }

    fn request() -> Request {
        Request::new(URL, Destination::Document)
    }

    /// Some moment, `seconds` from the one tests speak of, as HTTP dates
    /// are written.
    fn then(seconds: i64) -> String {
        let secs = (1_800_000_000 + seconds) as u64;
        let days = (secs / 86_400) as i64;
        let clock = secs % 86_400;
        let (year, month, day) = civil_from_days(days);
        // The epoch was a Thursday.
        const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
        format!(
            "{}, {:02} {} {:04} {:02}:{:02}:{:02} GMT",
            WEEKDAYS[((days + 4).rem_euclid(7)) as usize],
            day,
            MONTHS[(month - 1) as usize].to_ascii_uppercase(),
            year,
            clock / 3_600,
            (clock % 3_600) / 60,
            clock % 60
        )
    }

    #[test]
    fn the_dates_tests_write_are_read_back() {
        assert_eq!(then(0), "Fri, 15 JAN 2027 08:00:00 GMT");
        assert_eq!(
            date::parse(&then(0)),
            Some(UNIX_EPOCH + Duration::from_secs(1_800_000_000))
        );
    }

    /// The date of days since the epoch, for making headers in tests.
    fn civil_from_days(days: i64) -> (i64, u32, u32) {
        let days = days + 719_468;
        let era = days.div_euclid(146_097);
        let day_of_era = days.rem_euclid(146_097);
        let year_of_era =
            (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
        let year = year_of_era + era * 400;
        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let month = (5 * day_of_year + 2) / 153;
        let day = day_of_year - (153 * month + 2) / 5 + 1;
        (
            year + i64::from(month >= 10),
            ((month + 2) % 12 + 1) as u32,
            day as u32,
        )
    }

    fn now() -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(1_800_000_000)
    }

    fn keeps(status: u16, headers: &[(&str, &str)]) -> Policy {
        policy(&head(status, headers), now())
    }

    #[test]
    fn what_an_answer_says_of_itself() {
        assert!(!keeps(200, &[("cache-control", "no-store")]).storable);
        assert!(
            !keeps(202, &[]).storable,
            "not kept by default, and says nothing"
        );
        assert!(
            !keeps(200, &[]).storable,
            "keeps for no time, and cannot be checked"
        );
        assert!(keeps(200, &[("cache-control", "max-age=60, public")]).storable);
        assert_eq!(
            keeps(200, &[("cache-control", "Max-Age=\"60\"")]).keeps,
            Duration::from_secs(60)
        );
        assert!(!keeps(200, &[("cache-control", "max-age=soon")]).storable);
        assert!(!keeps(404, &[("last-modified", "")]).storable);
        assert!(!keeps(200, &[("cache-control", "max-age=60"), ("vary", "*")]).storable);
        assert_eq!(
            keeps(200, &[("vary", "Origin, Accept")]).varies,
            ["origin", "accept"]
        );
        // `no-cache` keeps an answer only to check it again.
        let checked = keeps(200, &[("cache-control", "no-cache"), ("etag", "\"a\"")]);
        assert!(checked.storable);
        assert_eq!(checked.keeps, Duration::ZERO);
        assert_eq!(checked.etag.as_deref(), Some("\"a\""));
    }

    #[test]
    fn how_long_an_answer_keeps() {
        // A third of its age is gone: `Age` says so.
        let aged = keeps(
            200,
            &[
                ("cache-control", "max-age=60"),
                ("age", "20"),
                ("date", &then(0)),
            ],
        );
        assert_eq!(aged.keeps, Duration::from_secs(40));
        // `Expires` counts from when it left, and is already stale if that
        // is past.
        let expires = keeps(200, &[("expires", &then(120)), ("date", &then(10))]);
        assert_eq!(expires.keeps, Duration::from_secs(110));
        assert_eq!(
            keeps(200, &[("expires", &then(0)), ("date", &then(0))]).keeps,
            Duration::ZERO
        );
        // A date ahead of the clock is trusted no further than now.
        let ahead = keeps(
            200,
            &[("cache-control", "max-age=60"), ("date", &then(600))],
        );
        assert_eq!(ahead.keeps, Duration::from_secs(60));
        // Without a word, a tenth of the time since it changed is guessed.
        let (modified, date) = (then(-1_000), then(0));
        let changed = [
            ("last-modified", modified.as_str()),
            ("date", date.as_str()),
        ];
        let guessed = keeps(200, &changed);
        assert!(guessed.storable);
        assert_eq!(guessed.keeps, Duration::from_secs(100));
        // A 404 keeps the same way.
        assert!(keeps(404, &changed).storable);
        let (modified, date) = (then(-1_000_000), then(0));
        let capped = keeps(
            200,
            &[
                ("last-modified", modified.as_str()),
                ("date", date.as_str()),
            ],
        );
        assert_eq!(capped.keeps, MAX_GUESS);
    }

    fn get(headers: &[(&str, &str)]) -> Request {
        headers.iter().fold(request(), |request, (name, value)| {
            request.with_header(*name, *value)
        })
    }

    fn answered(cache: &Cache, request: &Request, sent: &[(&str, &str)]) -> Option<Response> {
        let sent: Vec<(String, String)> = sent
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect();
        cache.fresh(request, &sent, Instant::now())
    }

    fn keep(cache: &Cache, status: u16, headers: &[(&str, &str)], sent: &[(&str, &str)]) {
        let sent: Vec<(String, String)> = sent
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect();
        cache.keep(
            &request(),
            head(status, headers),
            Bytes::from_static(b"kept"),
            &sent,
            false,
            now(),
        );
    }

    #[test]
    fn a_fresh_answer_is_served_and_a_stale_one_asked_about() {
        let cache = Cache::default();
        assert!(answered(&cache, &request(), &[]).is_none());
        keep(
            &cache,
            200,
            &[("cache-control", "max-age=60"), ("etag", "\"a\"")],
            &[],
        );
        let served = answered(&cache, &request(), &[]).expect("fresh");
        assert_eq!(served.status(), 200);
        assert_eq!(served.header("content-length"), Some("4"));
        // The way it was asked is part of the answer.
        assert!(
            answered(
                &cache,
                &get(&[("cache-control", "no-cache")]),
                &[("cache-control", "no-cache")]
            )
            .is_none()
        );
        let check = cache.to_check(&request(), &[]).expect("can be checked");
        assert_eq!(check, [("if-none-match".to_owned(), "\"a\"".to_owned())]);
        // Nothing is kept for another way of asking.
        let posted = get(&[]).with_method("POST");
        assert!(answered(&cache, &posted, &[]).is_none());
        assert!(cache.to_check(&posted, &[]).is_none());
        // And the server's word makes it fresh.
        assert!(cache.confirmed(&request(), &[]).is_some());
        assert!(answered(&cache, &request(), &[]).is_some());
        cache.forget(URL);
        assert!(answered(&cache, &request(), &[]).is_none());
        assert!(cache.to_check(&request(), &[]).is_none());
    }

    #[test]
    fn an_answer_varies_on_what_was_asked() {
        let cache = Cache::default();
        let headers = [("cache-control", "max-age=60"), ("vary", "Accept")];
        keep(&cache, 200, &headers, &[("accept", "text/html")]);
        assert!(answered(&cache, &request(), &[("accept", "text/html")]).is_some());
        assert!(answered(&cache, &request(), &[("accept", "*/*")]).is_none());
        assert!(answered(&cache, &request(), &[]).is_none());
    }

    #[test]
    fn a_stale_answer_that_cannot_be_checked_is_dropped() {
        let cache = Cache::default();
        keep(&cache, 200, &[("cache-control", "max-age=60")], &[]);
        assert!(answered(&cache, &request(), &[]).is_some());
        // Age it past its keeping.
        cache
            .lock()
            .entries
            .get_mut(&Key::of(&request()))
            .unwrap()
            .fresh_until = Instant::now();
        assert!(answered(&cache, &request(), &[]).is_none());
        assert!(cache.to_check(&request(), &[]).is_none());
        assert!(cache.lock().entries.is_empty());
        // One with a date can be.
        keep(
            &cache,
            200,
            &[
                ("cache-control", "max-age=60"),
                ("last-modified", &then(600)),
            ],
            &[],
        );
        cache
            .lock()
            .entries
            .get_mut(&Key::of(&request()))
            .unwrap()
            .fresh_until = Instant::now();
        let check = cache.to_check(&request(), &[]).expect("can be checked");
        assert_eq!(check[0].0, "if-modified-since");
    }

    #[test]
    fn the_least_recently_used_go_first() {
        let cache = Cache::default();
        for at in 0..=MAX_ENTRIES {
            let url = format!("https://cache.test/{at}");
            cache.keep(
                &Request::new(url, Destination::Document),
                head(200, &[("cache-control", "max-age=60")]),
                Bytes::from_static(b"0123456789"),
                &[],
                false,
                now(),
            );
        }
        assert_eq!(cache.lock().entries.len(), MAX_ENTRIES);
        // The first was kept longest ago, and never served since.
        assert!(cache.lock().entries.contains_key(&Key::of(&Request::new(
            "https://cache.test/1",
            Destination::Document
        ))));
        assert!(
            !cache
                .lock()
                .entries
                .contains_key(&Key::of(&request_with("https://cache.test/0")))
        );
        assert!(cache.lock().bytes <= MAX_BYTES);
    }

    fn request_with(url: &str) -> Request {
        Request::new(url, Destination::Document)
    }

    #[test]
    fn a_body_too_large_is_not_kept() {
        let cache = Cache::default();
        cache.keep(
            &request(),
            head(200, &[("cache-control", "max-age=60")]),
            Bytes::from(vec![0; MAX_ENTRY + 1]),
            &[],
            false,
            now(),
        );
        assert!(cache.lock().entries.is_empty());
    }
}
