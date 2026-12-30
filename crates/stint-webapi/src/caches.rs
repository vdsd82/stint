//! What `caches` keeps: answers to requests, by origin and by name, in the
//! memory of a storage profile. A page, its workers and the pages after it
//! see the same ones. `caches.js` is the scripts' side of it.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};

use crate::interop::{self, Args, Rv, Thrown};

/// What the caches of one origin may hold.
const ORIGIN_QUOTA: usize = 64 << 20;
/// What those of a whole profile may. The origin used longest ago gives way.
const PROFILE_QUOTA: usize = 256 << 20;
/// What an entry or a cache counts for besides what is in it, so that empty
/// ones are not free.
const OVERHEAD: usize = 256;

/// The caches of a storage profile.
#[derive(Default)]
pub(crate) struct Caches {
    clock: u64,
    origins: HashMap<String, Origin>,
}

#[derive(Default)]
struct Origin {
    /// When it was last used, by the profile's clock.
    used: u64,
    /// In the order they were made, which is the order they are searched in.
    named: Vec<(String, Kept)>,
}

/// A cache. A script that has it open goes on using it after its name is
/// deleted, as in a browser.
pub(crate) type Kept = Arc<Mutex<Cache>>;

#[derive(Default)]
pub(crate) struct Cache {
    entries: Vec<Entry>,
    size: usize,
}

struct Entry {
    /// Without its fragment, which matching ignores.
    url: String,
    /// The request's headers, which `Vary` looks at.
    headers: Headers,
    vary: Vec<String>,
    /// The request and the response as `caches.js` wrote them.
    request: String,
    response: String,
    body: Option<Arc<[u8]>>,
}

type Headers = Vec<(String, String)>;

struct Query {
    url: String,
    headers: Headers,
    ignore_search: bool,
    ignore_vary: bool,
}

/// Why entries could not be put.
#[derive(Debug, PartialEq, Eq)]
enum Refused {
    Quota,
    Twice,
}

fn locked<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn without_fragment(url: &str) -> &str {
    url.split('#').next().unwrap_or(url)
}

fn header<'a>(headers: &'a Headers, name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(known, _)| known == name)
        .map(|(_, value)| value.as_str())
}

/// Headers as `caches.js` sends them, one to a line.
fn parse_headers(lines: &str) -> Headers {
    lines
        .lines()
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect()
}

impl Entry {
    fn size(&self) -> usize {
        let headers: usize = self.headers.iter().map(|(k, v)| k.len() + v.len()).sum();
        OVERHEAD
            + self.url.len()
            + headers
            + self.request.len()
            + self.response.len()
            + self.body.as_ref().map_or(0, |body| body.len())
    }

    fn answers(&self, query: &Query) -> bool {
        let part = |url: &str| -> usize {
            if query.ignore_search {
                url.find('?').unwrap_or(url.len())
            } else {
                url.len()
            }
        };
        self.url[..part(&self.url)] == query.url[..part(&query.url)]
            && (query.ignore_vary
                || self
                    .vary
                    .iter()
                    .all(|name| header(&self.headers, name) == header(&query.headers, name)))
    }
}

impl Cache {
    /// The entries that answer `query`, or all of them.
    fn find<'a>(&'a self, query: Option<&'a Query>) -> impl Iterator<Item = &'a Entry> {
        self.entries
            .iter()
            .filter(move |entry| query.is_none_or(|query| entry.answers(query)))
    }

    fn remove(&mut self, query: &Query) -> bool {
        let before = self.entries.len();
        self.entries.retain(|entry| !entry.answers(query));
        self.size = self.entries.iter().map(Entry::size).sum();
        self.entries.len() != before
    }
}

impl Origin {
    fn size(&self) -> usize {
        self.named
            .iter()
            .map(|(name, cache)| OVERHEAD + name.len() + locked(cache).size)
            .sum()
    }

    fn named(&self, name: &str) -> Option<&Kept> {
        self.named
            .iter()
            .find(|(known, _)| known == name)
            .map(|(_, cache)| cache)
    }
}

impl Caches {
    fn origin(&mut self, origin: &str) -> &mut Origin {
        self.clock += 1;
        let clock = self.clock;
        let origin = self.origins.entry(origin.to_owned()).or_default();
        origin.used = clock;
        origin
    }

    fn open(&mut self, origin: &str, name: &str) -> Result<Kept, Refused> {
        let of = self.origin(origin);
        if let Some(cache) = of.named(name) {
            return Ok(Arc::clone(cache));
        }
        if of.size() + OVERHEAD + name.len() > ORIGIN_QUOTA {
            return Err(Refused::Quota);
        }
        let cache = Kept::default();
        of.named.push((name.to_owned(), Arc::clone(&cache)));
        self.make_room(origin);
        Ok(cache)
    }

    /// Put all of `entries` in `cache`, each in place of those it answers
    /// for, or none of them.
    fn put(&mut self, origin: &str, cache: &Kept, entries: Vec<Entry>) -> Result<(), Refused> {
        let queries: Vec<Query> = entries
            .iter()
            .map(|entry| Query {
                url: entry.url.clone(),
                headers: entry.headers.clone(),
                ignore_search: false,
                ignore_vary: false,
            })
            .collect();
        for (at, entry) in entries.iter().enumerate() {
            if queries[at + 1..].iter().any(|query| entry.answers(query)) {
                return Err(Refused::Twice);
            }
        }
        let of = self.origin(origin);
        // One whose name is gone counts by itself.
        let beside = if of.named.iter().any(|(_, known)| Arc::ptr_eq(known, cache)) {
            of.size() - locked(cache).size
        } else {
            0
        };
        {
            let mut cache = locked(cache);
            let replaced: HashSet<usize> = (0..cache.entries.len())
                .filter(|at| queries.iter().any(|q| cache.entries[*at].answers(q)))
                .collect();
            let freed: usize = replaced.iter().map(|at| cache.entries[*at].size()).sum();
            let added: usize = entries.iter().map(Entry::size).sum();
            let size = cache.size - freed + added;
            if beside + size > ORIGIN_QUOTA {
                return Err(Refused::Quota);
            }
            if !replaced.is_empty() {
                let mut at = 0;
                cache.entries.retain(|_| {
                    at += 1;
                    !replaced.contains(&(at - 1))
                });
            }
            cache.entries.extend(entries);
            cache.size = size;
        }
        self.make_room(origin);
        Ok(())
    }

    /// Drop the caches of the origins used longest ago, but not of `keep`,
    /// until the rest are within what a profile may hold.
    fn make_room(&mut self, keep: &str) {
        let mut size: usize = self.origins.values().map(Origin::size).sum();
        while size > PROFILE_QUOTA {
            let oldest = self
                .origins
                .iter()
                .filter(|(name, _)| *name != keep)
                .min_by_key(|(_, origin)| origin.used)
                .map(|(name, _)| name.clone());
            let Some(gone) = oldest.and_then(|name| self.origins.remove(&name)) else {
                return;
            };
            size -= gone.size();
        }
    }
}

/// Whether scripts of an origin have what a browser keeps for secure
/// contexts: those over a secure connection, or from this machine.
pub fn secure(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|url| match (url.scheme(), url.host()) {
        ("https", _) => true,
        ("http", Some(url::Host::Domain(name))) => {
            let name = name.trim_end_matches('.');
            name == "localhost" || name.ends_with(".localhost")
        }
        ("http", Some(url::Host::Ipv4(ip))) => ip.is_loopback(),
        ("http", Some(url::Host::Ipv6(ip))) => ip.is_loopback(),
        _ => false,
    })
}

fn throw(scope: &v8::PinScope<'_, '_>, why: &Refused) -> Thrown {
    let (name, message) = match why {
        Refused::Quota => ("QuotaExceededError", "Cache quota exceeded"),
        Refused::Twice => ("InvalidStateError", "The same request was given twice"),
    };
    crate::dom_exception::throw(scope, name, message)
}

/// `[url, headers, ignoreSearch, ignoreVary]`, or nothing for every entry.
fn query_arg<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: &Args<'s>,
    index: i32,
) -> Result<Option<Query>, Thrown> {
    let Ok(parts) = v8::Local::<v8::Array>::try_from(args.get(index)) else {
        return Ok(None);
    };
    Ok(Some(Query {
        url: without_fragment(&text_at(scope, parts, 0)?).to_owned(),
        headers: parse_headers(&text_at(scope, parts, 1)?),
        ignore_search: item(scope, parts, 2)?.is_true(),
        ignore_vary: item(scope, parts, 3)?.is_true(),
    }))
}

fn item<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    of: v8::Local<'s, v8::Array>,
    index: u32,
) -> Result<v8::Local<'s, v8::Value>, Thrown> {
    of.get_index(scope, index)
        .ok_or_else(|| interop::illegal(scope))
}

fn text_at<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    of: v8::Local<'s, v8::Array>,
    index: u32,
) -> Result<String, Thrown> {
    let value = item(scope, of, index)?;
    interop::to_string(scope, value)
}

/// `[url, headers, vary, request, response, body]`, as `caches.js` puts it.
fn entry<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    parts: v8::Local<'s, v8::Array>,
) -> Result<Entry, Thrown> {
    let body = item(scope, parts, 5)?;
    let body = v8::Local::<v8::Uint8Array>::try_from(body)
        .ok()
        .map(|view| {
            let mut bytes = vec![0; view.byte_length()];
            view.copy_contents(&mut bytes);
            bytes.into()
        });
    Ok(Entry {
        url: without_fragment(&text_at(scope, parts, 0)?).to_owned(),
        headers: parse_headers(&text_at(scope, parts, 1)?),
        vary: text_at(scope, parts, 2)?
            .split(',')
            .map(|name| name.trim().to_ascii_lowercase())
            .filter(|name| !name.is_empty())
            .collect(),
        request: text_at(scope, parts, 3)?,
        response: text_at(scope, parts, 4)?,
        body,
    })
}

/// The cache a script has open under the number `open` gave it.
fn opened<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: &Args<'s>,
    index: i32,
) -> Result<Kept, Thrown> {
    let id = interop::number_arg(scope, args, index, -1.0)?;
    let kept = interop::world(scope).open_caches.get(id as usize).cloned();
    kept.ok_or_else(|| interop::illegal(scope))
}

/// The one function behind `caches.js`: the operation, then what it takes.
pub(crate) fn ask<'s>(scope: &mut v8::PinScope<'s, '_>, args: Args<'s>, mut rv: Rv<'s>) {
    interop::run(scope, &mut rv, |scope| {
        let (caches, origin) = {
            let world = interop::world(scope);
            (world.storage.caches(), world.origin())
        };
        match interop::string_arg(scope, &args, 0)?.as_str() {
            "open" => {
                let name = interop::string_arg(scope, &args, 1)?;
                let cache = locked(&caches)
                    .open(&origin, &name)
                    .map_err(|why| throw(scope, &why))?;
                let mut world = interop::world_mut(scope);
                let open = &mut world.open_caches;
                let id = open
                    .iter()
                    .position(|known| Arc::ptr_eq(known, &cache))
                    .unwrap_or_else(|| {
                        open.push(cache);
                        open.len() - 1
                    });
                drop(world);
                Ok(interop::number(scope, id as f64))
            }
            "has" => {
                let name = interop::string_arg(scope, &args, 1)?;
                let has = locked(&caches).origin(&origin).named(&name).is_some();
                Ok(interop::boolean(scope, has))
            }
            "drop" => {
                let name = interop::string_arg(scope, &args, 1)?;
                let mut caches = locked(&caches);
                let named = &mut caches.origin(&origin).named;
                let before = named.len();
                named.retain(|(known, _)| *known != name);
                Ok(interop::boolean(scope, named.len() != before))
            }
            "names" => {
                let names: Vec<String> = locked(&caches)
                    .origin(&origin)
                    .named
                    .iter()
                    .map(|(name, _)| name.clone())
                    .collect();
                let names: Vec<_> = names.iter().map(|n| interop::string(scope, n)).collect();
                Ok(v8::Array::new_with_elements(scope, &names).cast())
            }
            // The first answer in any cache, or in the one named.
            "search" => {
                let name = interop::optional_string_arg(scope, &args, 1)?;
                let Some(query) = query_arg(scope, &args, 2)? else {
                    return Err(interop::illegal(scope));
                };
                let searched: Vec<Kept> = locked(&caches)
                    .origin(&origin)
                    .named
                    .iter()
                    .filter(|(known, _)| name.as_ref().is_none_or(|name| name == known))
                    .map(|(_, cache)| Arc::clone(cache))
                    .collect();
                let found = searched
                    .iter()
                    .find_map(|cache| locked(cache).find(Some(&query)).next().map(answer));
                Ok(match found {
                    Some(found) => hand_over(scope, found),
                    None => interop::undefined(scope),
                })
            }
            // The answers in an open cache: the first alone if so asked.
            "match" => {
                let cache = opened(scope, &args, 1)?;
                let query = query_arg(scope, &args, 2)?;
                let most = if args.get(3).is_true() { 1 } else { usize::MAX };
                let found: Vec<_> = locked(&cache)
                    .find(query.as_ref())
                    .take(most)
                    .map(answer)
                    .collect();
                let found: Vec<_> = found
                    .into_iter()
                    .map(|found| hand_over(scope, found))
                    .collect();
                Ok(v8::Array::new_with_elements(scope, &found).cast())
            }
            "keys" => {
                let cache = opened(scope, &args, 1)?;
                let query = query_arg(scope, &args, 2)?;
                let keys: Vec<String> = locked(&cache)
                    .find(query.as_ref())
                    .map(|entry| entry.request.clone())
                    .collect();
                let keys: Vec<_> = keys.iter().map(|k| interop::string(scope, k)).collect();
                Ok(v8::Array::new_with_elements(scope, &keys).cast())
            }
            "put" => {
                let cache = opened(scope, &args, 1)?;
                let Ok(list) = v8::Local::<v8::Array>::try_from(args.get(2)) else {
                    return Err(interop::illegal(scope));
                };
                let mut entries = Vec::new();
                for index in 0..list.length() {
                    let parts = item(scope, list, index)?;
                    let parts = v8::Local::<v8::Array>::try_from(parts)
                        .map_err(|_| interop::illegal(scope))?;
                    entries.push(entry(scope, parts)?);
                }
                locked(&caches)
                    .put(&origin, &cache, entries)
                    .map_err(|why| throw(scope, &why))?;
                Ok(interop::undefined(scope))
            }
            "remove" => {
                let cache = opened(scope, &args, 1)?;
                let Some(query) = query_arg(scope, &args, 2)? else {
                    return Err(interop::illegal(scope));
                };
                let removed = locked(&cache).remove(&query);
                Ok(interop::boolean(scope, removed))
            }
            _ => Err(interop::illegal(scope)),
        }
    });
}

/// What an entry answers with, out from under the lock.
type Found = (String, Option<Arc<[u8]>>);

fn answer(entry: &Entry) -> Found {
    (entry.response.clone(), entry.body.clone())
}

/// `[response, body]`, with a copy of the body that is the script's own.
fn hand_over<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    (response, body): Found,
) -> v8::Local<'s, v8::Value> {
    let response = interop::string(scope, &response);
    let body = match body {
        Some(body) => crate::resources::array(scope, body.to_vec()),
        None => interop::null(scope),
    };
    v8::Array::new_with_elements(scope, &[response, body]).cast()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(url: &str, size: usize) -> Entry {
        Entry {
            url: url.to_owned(),
            headers: Vec::new(),
            vary: Vec::new(),
            request: String::new(),
            response: String::new(),
            body: Some(vec![0; size].into()),
        }
    }

    #[test]
    fn an_origin_keeps_to_its_quota_and_a_refused_put_changes_nothing() {
        let mut caches = Caches::default();
        let cache = caches.open("https://a.test", "one").unwrap();
        let half = ORIGIN_QUOTA / 2;
        caches
            .put("https://a.test", &cache, vec![entry("/a", half)])
            .unwrap();
        let more = vec![entry("/a", 1), entry("/b", ORIGIN_QUOTA)];
        assert_eq!(
            caches.put("https://a.test", &cache, more),
            Err(Refused::Quota)
        );
        assert_eq!(locked(&cache).entries.len(), 1);
        // Another cache of the origin counts towards the same quota, and
        // what a put replaces does not.
        let other = caches.open("https://a.test", "two").unwrap();
        assert_eq!(
            caches.put("https://a.test", &other, vec![entry("/a", half)]),
            Err(Refused::Quota)
        );
        for _ in 0..3 {
            caches
                .put("https://a.test", &cache, vec![entry("/a", half)])
                .unwrap();
        }
        let size = locked(&cache).size;
        assert_eq!(size, locked(&cache).entries[0].size());
    }

    #[test]
    fn a_full_profile_drops_the_caches_of_the_origin_used_longest_ago() {
        let mut caches = Caches::default();
        let origins = ["a", "b", "c", "d", "e"].map(|name| format!("https://{name}.test"));
        for origin in &origins {
            // The first is used again each time, so it is never the oldest.
            caches.origin(&origins[0]);
            let cache = caches.open(origin, "one").unwrap();
            caches
                .put(origin, &cache, vec![entry("/", ORIGIN_QUOTA - 4096)])
                .unwrap();
        }
        let kept: Vec<bool> = origins
            .iter()
            .map(|origin| caches.origins.contains_key(origin))
            .collect();
        assert_eq!(kept, [true, false, true, true, true]);
    }

    #[test]
    fn only_a_secure_page_or_one_of_this_machine_is_a_secure_context() {
        for (url, may) in [
            ("https://shop.test/", true),
            ("http://shop.test/", false),
            ("http://localhost:3000/", true),
            ("http://app.localhost/", true),
            ("http://127.0.0.1:8080/", true),
            ("http://[::1]/", true),
            ("http://10.0.0.1/", false),
            ("http://localhost.evil.test/", false),
            ("about:blank", false),
            ("null", false),
        ] {
            assert_eq!(secure(url), may, "{url}");
        }
    }
}
