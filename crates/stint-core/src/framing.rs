//! Whether a document may be shown in a frame, as the document says
//! itself: through `X-Frame-Options` and the `frame-ancestors` directive
//! of `Content-Security-Policy`. A document that may not is not shown, and
//! the console of the frame that asked for it says why.

use url::Url;

/// Why the document at `url`, which came with `headers`, may not be shown
/// under the frames whose origins are `ancestors`, the one showing it
/// first. `None` when it may.
pub(crate) fn refused(
    headers: &[(String, String)],
    url: &str,
    ancestors: &[String],
) -> Option<String> {
    let own = Url::parse(url)
        .ok()
        .map(|url| url.origin().ascii_serialization());
    for value in header(headers, "x-frame-options") {
        // One option, or several separated by commas.
        for option in value.split(',').map(str::trim) {
            let option = option.to_ascii_lowercase();
            if option == "deny" {
                return Some(format!(
                    "Refused to display '{url}' in a frame because it set 'X-Frame-Options' to 'deny'."
                ));
            }
            if option == "sameorigin"
                && ancestors
                    .first()
                    .is_some_and(|over| Some(over) != own.as_ref())
            {
                return Some(format!(
                    "Refused to display '{url}' in a frame because it set 'X-Frame-Options' to 'sameorigin', but its origin is not the origin of the frame showing it."
                ));
            }
        }
    }
    // Every policy that has the directive must let every ancestor through.
    for value in header(headers, "content-security-policy") {
        let Some(list) = directive(value, "frame-ancestors") else {
            continue;
        };
        let sources: Vec<&str> = list.split_ascii_whitespace().collect();
        let none = sources.first() == Some(&"'none'");
        let some_over = ancestors.iter().any(|over| {
            !sources
                .iter()
                .any(|source| allows(source, over, own.as_deref()))
        });
        if none || some_over {
            return Some(format!(
                "Refused to frame '{url}' because an ancestor violates the following Content Security Policy directive: \"frame-ancestors {list}\"."
            ));
        }
    }
    None
}

/// Every value of the header `name`.
fn header<'a>(headers: &'a [(String, String)], name: &str) -> impl Iterator<Item = &'a str> {
    headers
        .iter()
        .filter(move |(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

/// The value of `name` in a policy, with the directives it does have left
/// out of it.
fn directive<'a>(policy: &'a str, name: &str) -> Option<&'a str> {
    policy.split(';').find_map(|part| {
        let (directive, value) = part.trim().split_once(char::is_whitespace)?;
        (directive.eq_ignore_ascii_case(name)).then(|| value.trim())
    })
}

/// Whether a `frame-ancestors` source lets the origin `over` show the
/// document, whose own origin is `own`.
fn allows(source: &str, over: &str, own: Option<&str>) -> bool {
    if source.eq_ignore_ascii_case("'self'") {
        return own == Some(over);
    }
    let Ok(over) = Url::parse(over) else {
        return false;
    };
    let (scheme, rest) = match source.split_once("://") {
        Some((scheme, rest)) => (Some(scheme), rest),
        None => match source.strip_suffix(':') {
            // A scheme alone: `https:`.
            Some(scheme) => return over.scheme() == scheme,
            None => (None, source),
        },
    };
    if scheme.is_some_and(|scheme| scheme != over.scheme()) {
        return false;
    }
    let authority = rest.split('/').next().unwrap_or_default();
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    let wanted = over.host_str().unwrap_or_default();
    let host = host.to_ascii_lowercase();
    let host_matches = host == "*"
        || host == wanted
        || host
            .strip_prefix("*.")
            .is_some_and(|domain| wanted == domain || wanted.ends_with(&format!(".{domain}")));
    let port_matches = match port {
        Some("*") => true,
        // The scheme's own port, written or not.
        Some(port) => port.parse::<u16>().ok() == over.port_or_known_default(),
        None => over.port().is_none(),
    };
    host_matches && port_matches
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = "https://frames.test/page.html";
    const A: &str = "https://a.test";

    fn headers(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect()
    }

    #[test]
    fn a_document_that_says_nothing_may_be_shown_anywhere() {
        assert_eq!(refused(&[], PAGE, &[A.into()]), None);
    }

    #[test]
    fn x_frame_options_is_read_as_browsers_read_it() {
        let deny = headers(&[("X-Frame-Options", "DENY")]);
        assert!(refused(&deny, PAGE, &[A.into()]).is_some());
        let same = headers(&[("x-frame-options", "SAMEORIGIN")]);
        let other = vec![A.to_owned()];
        assert!(refused(&same, PAGE, &other).is_some());
        let own = vec!["https://frames.test".to_owned()];
        assert_eq!(refused(&same, PAGE, &own), None);
        // The parent alone decides, whoever is over it.
        let over = vec![A.to_owned(), "https://frames.test".to_owned()];
        assert!(refused(&same, PAGE, &over).is_some());
    }

    #[test]
    fn frame_ancestors_must_let_every_ancestor_through() {
        let none = headers(&[("Content-Security-Policy", "frame-ancestors 'none'")]);
        assert!(refused(&none, PAGE, &[A.into()]).is_some());
        let self_only = headers(&[(
            "content-security-policy",
            "default-src *; frame-ancestors 'self'",
        )]);
        assert_eq!(
            refused(&self_only, PAGE, &["https://frames.test".into()]),
            None
        );
        assert!(refused(&self_only, PAGE, &[A.into()]).is_some());
        let list = headers(&[(
            "Content-Security-Policy",
            "frame-ancestors https://*.a.test:443 http://b.test",
        )]);
        let under = vec!["https://sub.a.test".to_owned(), "http://b.test".to_owned()];
        assert_eq!(refused(&list, PAGE, &under), None);
        let deep = vec!["https://sub.a.test".to_owned(), "https://c.test".to_owned()];
        let why = refused(&list, PAGE, &deep).expect("refused");
        assert!(why.contains("frame-ancestors https://*.a.test:443 http://b.test"));
        // A directive that is not there says nothing.
        let other = headers(&[("Content-Security-Policy", "script-src 'self'")]);
        assert_eq!(refused(&other, PAGE, &[A.into()]), None);
    }
}
