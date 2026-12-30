//! The cookies a session keeps, and who gets to see them.
//!
//! The transport's store decides by domain, path, `Secure` and expiry. Two
//! things it leaves to us: `HttpOnly`, which keeps a cookie from scripts,
//! and `SameSite`, which keeps it from requests other sites cause.

use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use cookie::SameSite;
use url::Url;
use wreq::cookie::{Cookie, CookieStore, Cookies, IntoCookie, Jar as Store};
use wreq::header::HeaderValue;
use wreq::{Uri, Version};

/// A session's cookies. Clones share one store, which lives in memory.
#[derive(Clone, Debug, Default)]
pub struct Jar(Arc<Kept>);

/// The transport's store, and the hosts that put cookies in it: it does not
/// tell whose a cookie without a `Domain` is, which saving one has to.
#[derive(Debug, Default)]
pub(crate) struct Kept {
    store: Store,
    hosts: Mutex<BTreeSet<String>>,
}

impl std::ops::Deref for Kept {
    type Target = Store;

    fn deref(&self) -> &Store {
        &self.store
    }
}

impl Kept {
    fn add(&self, cookie: impl IntoCookie, url: &str) {
        if let Ok(url) = Url::parse(url)
            && let Some(host) = url.host_str()
        {
            self.note(host);
        }
        self.store.add(cookie, url);
    }

    fn note(&self, host: &str) {
        let mut hosts = self.hosts.lock().unwrap_or_else(PoisonError::into_inner);
        if !hosts.contains(host) {
            hosts.insert(host.to_owned());
        }
    }
}

impl CookieStore for Kept {
    fn set_cookies(&self, headers: &mut dyn Iterator<Item = &HeaderValue>, uri: &Uri) {
        if let Some(host) = uri.host() {
            self.note(&host.to_ascii_lowercase());
        }
        self.store.set_cookies(headers, uri);
    }

    fn cookies(&self, uri: &Uri, version: Version) -> Cookies {
        self.store.cookies(uri, version)
    }
}

impl Jar {
    /// What `document.cookie` reads at `url`.
    pub fn visible(&self, url: &str) -> String {
        line(
            matching(&self.0, url)
                .iter()
                .filter(|cookie| !cookie.http_only()),
        )
    }

    /// Whether there are cookies to send to `url`.
    pub(crate) fn has(&self, url: &str) -> bool {
        self.0.matches(url).next().is_some()
    }

    /// Apply one `document.cookie` assignment made at `url`. A script can
    /// neither make an `HttpOnly` cookie nor replace or delete one.
    pub fn set_from_script(&self, url: &str, text: &str) {
        let (Some(cookie), Ok(mut scope)) = (text.into_cookie(), Url::parse(url)) else {
            return;
        };
        if cookie.http_only() || !prefix_allows(&cookie) {
            return;
        }
        // Look where the cookie would be kept, which need not be where the
        // document is. As https, so that `Secure` ones are found as well.
        let path = match cookie.path() {
            Some(path) if path.starts_with('/') => path.to_owned(),
            _ => match scope.path().rfind('/') {
                Some(end) if end > 0 => scope.path()[..end].to_owned(),
                _ => "/".to_owned(),
            },
        };
        if let Some(domain) = cookie.domain()
            && scope.set_host(Some(domain)).is_err()
        {
            return;
        }
        let _ = scope.set_scheme("https");
        scope.set_path(&path);
        scope.set_query(None);
        scope.set_fragment(None);
        if self
            .0
            .matches(scope.as_str())
            .any(|kept| kept.http_only() && kept.name() == cookie.name())
        {
            return;
        }
        self.0.add(cookie, url);
    }

    /// Take the cookies in a file: the JSON array that CDP, Puppeteer and
    /// Playwright write, or the `cookies.txt` of curl and wget. Answers how
    /// many there were.
    pub fn load(&self, text: &str) -> Result<usize, String> {
        let saved: Vec<Saved> = if text.trim_start().starts_with('[') {
            serde_json::from_str(text).map_err(|error| error.to_string())?
        } else {
            netscape(text)?
        };
        let mut taken = 0;
        for cookie in saved {
            // Some name the page it is for in place of its domain.
            let named = cookie.url.as_deref().and_then(|url| Url::parse(url).ok());
            let domain = match &named {
                Some(url) if cookie.domain.is_empty() => {
                    url.host_str().unwrap_or_default().to_owned()
                }
                _ => cookie.domain.clone(),
            };
            let host = domain.trim_start_matches('.');
            let odd = |text: &str| text.contains([';', '\r', '\n', '\0']);
            if cookie.name.is_empty()
                || odd(&cookie.name)
                || odd(&cookie.value)
                || odd(cookie.path.as_deref().unwrap_or_default())
            {
                return Err(format!("{:?} is not a cookie", cookie.name));
            }
            let scheme = if cookie.secure { "https" } else { "http" };
            let url = format!("{scheme}://{host}/");
            if host.is_empty() || Url::parse(&url).is_err() {
                return Err(format!("{:?} has no domain", cookie.name));
            }
            // One that has ended is as good as not there.
            let now = now();
            if cookie.expires.is_some_and(|at| at > 0.0 && at <= now) {
                continue;
            }
            let mut made = cookie::Cookie::build((cookie.name, cookie.value))
                .path(cookie.path.unwrap_or_else(|| "/".into()))
                .secure(cookie.secure)
                .http_only(cookie.http_only);
            // Without the dot, it is for that host alone.
            if domain.starts_with('.') {
                made = made.domain(host.to_owned());
            }
            if let Some(at) = cookie.expires.filter(|at| *at > 0.0) {
                let left = (at - now).min(400.0 * 86400.0);
                made = made.max_age(cookie::time::Duration::seconds_f64(left));
            }
            made = match cookie.same_site.as_deref() {
                Some("Strict") => made.same_site(SameSite::Strict),
                Some("Lax") => made.same_site(SameSite::Lax),
                Some("None") => made.same_site(SameSite::None),
                _ => made,
            };
            self.0.add(made.build().to_string().as_str(), url.as_str());
            taken += 1;
        }
        Ok(taken)
    }

    /// Forget the cookies of this name, or all of them, of this domain and
    /// path where those are given.
    pub fn remove(&self, name: Option<&str>, domain: Option<&str>, path: Option<&str>) {
        let bare = |domain: &str| domain.trim_start_matches('.').to_ascii_lowercase();
        for cookie in self.list() {
            let kept_at = cookie.path.as_deref().unwrap_or("/");
            let host = bare(&cookie.domain);
            if name.is_none_or(|name| name == cookie.name)
                && domain.is_none_or(|domain| bare(domain) == host)
                && path.is_none_or(|path| path == kept_at)
            {
                let gone = cookie::Cookie::new(cookie.name, "");
                self.0
                    .remove(gone, format!("https://{host}{kept_at}").as_str());
            }
        }
    }

    /// Every cookie, as the JSON that [`Jar::load`] reads.
    pub fn save(&self) -> String {
        serde_json::to_string_pretty(&self.list()).expect("cookies serialize")
    }

    fn list(&self) -> Vec<Saved> {
        let now = now();
        let all: Vec<_> = self.0.get_all().collect();
        let paths: BTreeSet<&str> = all.iter().filter_map(Cookie::path).collect();
        let hosts = self.0.hosts.lock().unwrap_or_else(PoisonError::into_inner);
        // Those for one host alone, by asking for each host's.
        let mut seen = BTreeSet::new();
        let mut kept: Vec<(String, Cookie<'static>)> = Vec::new();
        for host in hosts.iter() {
            for path in &paths {
                for cookie in self.0.matches(format!("https://{host}{path}").as_str()) {
                    let own = (
                        host,
                        cookie.name().to_owned(),
                        cookie.path().map(str::to_owned),
                    );
                    if cookie.domain().is_none() && seen.insert(own) {
                        kept.push((host.clone(), cookie));
                    }
                }
            }
        }
        // The dot says that the hosts below the domain get it too.
        kept.extend(all.iter().filter_map(|cookie| {
            let domain = cookie.domain()?.trim_start_matches('.');
            Some((format!(".{domain}"), cookie.clone()))
        }));
        kept.into_iter()
            .map(|(domain, kept)| Saved {
                name: kept.name().to_owned(),
                value: kept.value().to_owned(),
                domain,
                url: None,
                path: kept.path().map(str::to_owned),
                expires: Some(
                    kept.max_age()
                        .map(|left| now + left.as_secs_f64())
                        .or_else(|| {
                            let at = kept.expires()?;
                            Some(at.duration_since(UNIX_EPOCH).ok()?.as_secs_f64())
                        })
                        .unwrap_or(-1.0),
                ),
                http_only: kept.http_only(),
                secure: kept.secure(),
                same_site: cookie::Cookie::from(kept.clone())
                    .same_site()
                    .map(|site| site.to_string()),
            })
            .collect()
    }

    pub(crate) fn store(&self) -> Arc<Kept> {
        Arc::clone(&self.0)
    }

    /// The jar as a request to another origin, caused by `document`, may
    /// use it.
    pub(crate) fn for_other_origin(&self, document: Option<&str>) -> OtherOrigin {
        OtherOrigin {
            store: self.store(),
            document: document.and_then(|url| Url::parse(url).ok()),
        }
    }
}

/// A cookie in a file, by the names CDP gives its parts.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Saved {
    name: String,
    value: String,
    #[serde(default)]
    domain: String,
    #[serde(default, skip_serializing)]
    url: Option<String>,
    path: Option<String>,
    /// Seconds since 1970, or -1 for one that ends with the session.
    #[serde(alias = "expirationDate")]
    expires: Option<f64>,
    #[serde(default)]
    http_only: bool,
    #[serde(default)]
    secure: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    same_site: Option<String>,
}

/// The lines of a `cookies.txt`: seven fields with tabs between them.
fn netscape(text: &str) -> Result<Vec<Saved>, String> {
    let mut saved = Vec::new();
    for (at, line) in text.lines().enumerate() {
        let (line, http_only) = match line.strip_prefix("#HttpOnly_") {
            Some(line) => (line, true),
            None => (line, false),
        };
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        let [domain, below, path, secure, expires, name, value] = fields[..] else {
            return Err(format!("line {} is not a cookie", at + 1));
        };
        let host = domain.trim_start_matches('.');
        saved.push(Saved {
            name: name.to_owned(),
            value: value.to_owned(),
            url: None,
            domain: if below.eq_ignore_ascii_case("true") {
                format!(".{host}")
            } else {
                host.to_owned()
            },
            path: Some(path.to_owned()),
            expires: expires.parse().ok(),
            http_only,
            secure: secure.eq_ignore_ascii_case("true"),
            same_site: None,
        });
    }
    Ok(saved)
}

fn now() -> f64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0.0, |since| since.as_secs_f64())
}

/// `__Secure-` and `__Host-` are promises about a cookie's attributes.
fn prefix_allows(cookie: &Cookie<'_>) -> bool {
    let name = cookie.name().to_ascii_lowercase();
    if name.starts_with("__host-") {
        cookie.secure() && cookie.path() == Some("/") && cookie.domain().is_none()
    } else {
        !name.starts_with("__secure-") || cookie.secure()
    }
}

/// The cookies for `url`: the longest path first, then the oldest.
fn matching(store: &Store, url: &str) -> Vec<Cookie<'static>> {
    let mut found: Vec<_> = store.matches(url).collect();
    if found.len() > 1 {
        let id = |cookie: &Cookie<'_>| {
            [Some(cookie.name()), cookie.path(), cookie.domain()].map(|t| t.map(str::to_owned))
        };
        let ages: Vec<_> = store.get_all().map(|cookie| id(&cookie)).collect();
        found.sort_by_cached_key(|cookie| {
            let own = id(cookie);
            (
                Reverse(cookie.path().map_or(0, str::len)),
                ages.iter().position(|other| *other == own),
            )
        });
    }
    found
}

fn line<'a>(cookies: impl Iterator<Item = &'a Cookie<'static>>) -> String {
    cookies
        .map(|cookie| format!("{}={}", cookie.name(), cookie.value()))
        .collect::<Vec<_>>()
        .join("; ")
}

/// Whether `host` is `domain` or below it.
fn within(host: &str, domain: &str) -> bool {
    host.strip_suffix(domain)
        .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
}

/// A jar seen from a page of another origin.
///
/// Which hosts are one site takes a public suffix list to tell. Without it
/// this errs on the side of keeping cookies back: hosts are one site when
/// one is below the other, or for a cookie whose own `Domain` covers both.
pub(crate) struct OtherOrigin {
    store: Arc<Kept>,
    document: Option<Url>,
}

impl OtherOrigin {
    fn allows(&self, uri: &Uri, cookie: &Cookie<'static>) -> bool {
        if cookie.secure()
            && cookie::Cookie::from(cookie.clone()).same_site() == Some(SameSite::None)
        {
            return true;
        }
        let (Some(document), Some(target)) = (&self.document, uri.host()) else {
            return false;
        };
        let Some(host) = document.host_str() else {
            return false;
        };
        uri.scheme_str() == Some(document.scheme())
            && (within(host, target)
                || within(target, host)
                || cookie
                    .domain()
                    .is_some_and(|domain| within(host, domain) && within(target, domain)))
    }
}

impl CookieStore for OtherOrigin {
    fn set_cookies(&self, headers: &mut dyn Iterator<Item = &HeaderValue>, uri: &Uri) {
        for cookie in headers
            .filter_map(|value| std::str::from_utf8(value.as_bytes()).ok())
            .filter_map(IntoCookie::into_cookie)
        {
            if self.allows(uri, &cookie) {
                self.store.add(cookie, &uri.to_string());
            }
        }
    }

    fn cookies(&self, uri: &Uri, _: Version) -> Cookies {
        let found = matching(&self.store, &uri.to_string());
        let line = line(found.iter().filter(|cookie| self.allows(uri, cookie)));
        match HeaderValue::from_str(&line) {
            Ok(value) if !line.is_empty() => Cookies::Compressed(value),
            _ => Cookies::Empty,
        }
    }
}

/// Sends no cookies and keeps none.
pub(crate) struct NoCookies;

impl CookieStore for NoCookies {
    fn set_cookies(&self, _: &mut dyn Iterator<Item = &HeaderValue>, _: &Uri) {}
    fn cookies(&self, _: &Uri, _: Version) -> Cookies {
        Cookies::Empty
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_cookies_come_back_for_the_same_hosts() {
        let jar = Jar::default();
        jar.set_from_script("https://www.shop.test/", "own=1; Max-Age=1000");
        jar.set_from_script("https://www.shop.test/", "wide=1; Domain=shop.test; Secure");
        jar.set_from_script("https://www.shop.test/a/b", "deep=1; Path=/a; SameSite=Lax");
        jar.set_from_script("https://other.test/", "own=2");
        let again = Jar::default();
        assert_eq!(again.load(&jar.save()), Ok(4));
        for url in [
            "https://www.shop.test/",
            "https://www.shop.test/a/c",
            "https://api.shop.test/",
            "https://other.test/",
            "http://www.shop.test/",
        ] {
            let sorted = |jar: &Jar| {
                let mut all: Vec<_> = jar.visible(url).split("; ").map(str::to_owned).collect();
                all.sort();
                all
            };
            assert_eq!(sorted(&again), sorted(&jar), "{url}");
        }
        assert_eq!(again.visible("https://api.shop.test/"), "wide=1");
        assert_eq!(again.visible("https://other.test/"), "own=2");
    }

    #[test]
    fn a_cookies_txt_is_read() {
        let jar = Jar::default();
        let text = "# Netscape HTTP Cookie File\n\
            .shop.test\tTRUE\t/\tFALSE\t0\twide\t1\n\
            #HttpOnly_www.shop.test\tFALSE\t/\tFALSE\t0\thidden\t1\n\
            www.shop.test\tFALSE\t/\tFALSE\t100\tended\t1\n";
        assert_eq!(jar.load(text), Ok(2));
        assert_eq!(jar.visible("https://api.shop.test/"), "wide=1");
        assert_eq!(jar.visible("https://www.shop.test/"), "wide=1");
        assert!(jar.save().contains("hidden"));
        jar.remove(Some("wide"), Some("shop.test"), None);
        assert_eq!(jar.visible("https://api.shop.test/"), "");
        assert!(jar.save().contains("hidden"));
        jar.remove(None, None, None);
        assert_eq!(jar.save(), "[]");
        let named = r#"[{"name":"a","value":"b","url":"https://a.test/x"}]"#;
        assert_eq!(jar.load(named), Ok(1));
        assert_eq!(jar.visible("https://a.test/"), "a=b");
        assert!(
            jar.load(&named.replace("\"b\"", "\"b; Domain=test\""))
                .is_err()
        );
        assert!(jar.load("nonsense").is_err());
        assert!(jar.load("[{\"name\":\"a\",\"value\":\"b\"}]").is_err());
    }

    const PAGE: &str = "https://www.shop.test/cart/list";

    #[test]
    fn scripts_neither_see_nor_touch_http_only_cookies() {
        let jar = Jar::default();
        jar.0.add("session=server; HttpOnly; Path=/", PAGE);
        jar.0.add("deep=server; HttpOnly; Path=/admin", PAGE);
        jar.0.add("city=Pune; Path=/", PAGE);
        assert_eq!(jar.visible(PAGE), "city=Pune");
        for text in [
            "session=script; Path=/",
            "session=; Path=/; Max-Age=0",
            "deep=script; Path=/admin",
            "mine=1; HttpOnly",
            "__Host-a=1; Path=/",
            "__Secure-a=1",
            "elsewhere=1; Domain=other.test",
        ] {
            jar.set_from_script(PAGE, text);
        }
        assert_eq!(jar.visible(PAGE), "city=Pune");
        assert_eq!(
            jar.0
                .get("session", "https://www.shop.test/")
                .unwrap()
                .value(),
            "server"
        );
        assert_eq!(
            jar.0
                .get("deep", "https://www.shop.test/admin")
                .unwrap()
                .value(),
            "server"
        );
        // Another site's cookie of the same name is no obstacle.
        jar.set_from_script("https://other.test/", "session=theirs");
        assert_eq!(jar.visible("https://other.test/"), "session=theirs");
    }

    #[test]
    fn scripts_set_replace_and_delete_their_cookies() {
        let jar = Jar::default();
        jar.set_from_script(PAGE, "a=1; Path=/");
        jar.set_from_script(PAGE, "b=2; Path=/");
        jar.set_from_script(PAGE, "near=3");
        assert_eq!(jar.visible(PAGE), "near=3; a=1; b=2");
        assert_eq!(jar.visible("https://www.shop.test/"), "a=1; b=2");
        jar.set_from_script(PAGE, "a=; Path=/; Expires=Thu, 01 Jan 1970 00:00:00 GMT");
        assert_eq!(jar.visible("https://www.shop.test/"), "b=2");
    }

    #[test]
    fn other_sites_get_only_the_cookies_meant_for_them() {
        let jar = Jar::default();
        let api = "https://api.shop.test/";
        for text in [
            "plain=1",
            "lax=1; SameSite=Lax",
            "insecure=1; SameSite=None",
            "shared=1; Domain=shop.test; SameSite=Lax",
            "open=1; SameSite=None; Secure",
        ] {
            jar.0.add(text, api);
        }
        let sent = |document: &str| {
            let uri = api.parse().unwrap();
            match jar
                .for_other_origin(Some(document))
                .cookies(&uri, Version::HTTP_11)
            {
                Cookies::Compressed(value) => value.to_str().unwrap().to_owned(),
                _ => String::new(),
            }
        };
        assert_eq!(sent("https://evil.test/"), "open=1");
        assert_eq!(sent("https://notshop.test/"), "open=1");
        assert_eq!(sent("http://shop.test/"), "open=1");
        assert_eq!(sent("https://www.shop.test/"), "shared=1; open=1");
        assert_eq!(sent("https://shop.test/").split("; ").count(), 5);

        let kept = Jar::default();
        let headers = ["a=1", "b=1; SameSite=None; Secure"].map(HeaderValue::from_static);
        kept.for_other_origin(Some("https://evil.test/"))
            .set_cookies(&mut headers.iter(), &api.parse().unwrap());
        assert_eq!(kept.visible(api), "b=1");
    }
}
