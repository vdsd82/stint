//! The cookies a session keeps, and who gets to see them.
//!
//! The transport's store decides by domain, path, `Secure` and expiry. Two
//! things it leaves to us: `HttpOnly`, which keeps a cookie from scripts,
//! and `SameSite`, which keeps it from requests other sites cause.

use std::cmp::Reverse;
use std::sync::Arc;

use cookie::SameSite;
use url::Url;
use wreq::cookie::{Cookie, CookieStore, Cookies, IntoCookie, Jar as Store};
use wreq::header::HeaderValue;
use wreq::{Uri, Version};

/// A session's cookies. Clones share one store, which lives in memory.
#[derive(Clone, Debug, Default)]
pub struct Jar(Arc<Store>);

impl Jar {
    /// What `document.cookie` reads at `url`.
    pub fn visible(&self, url: &str) -> String {
        line(
            matching(&self.0, url)
                .iter()
                .filter(|cookie| !cookie.http_only()),
        )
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

    pub(crate) fn store(&self) -> Arc<Store> {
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
    store: Arc<Store>,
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
                self.store.add(cookie, uri);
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
