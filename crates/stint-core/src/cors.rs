//! What a page may send to another origin, and what it may read back: the
//! CORS protocol, as the Fetch standard has it.

use stint_net::{Client, Credentials, Destination, Request, Response};
use stint_webapi::resources::{Call, Mode, simple_header};

use crate::resources::Reply;
use crate::scripts::decode;

type Headers = [(String, String)];

/// Response headers a page may read without being told so.
const READABLE: [&str; 7] = [
    "cache-control",
    "content-language",
    "content-length",
    "content-type",
    "expires",
    "last-modified",
    "pragma",
];

/// Send a page's request. `outside` is the client for other origins, which
/// has none of the caller's own headers. The error is for the console, and
/// empty when there is nothing to say that the page cannot see itself.
pub(crate) async fn send(
    client: &Client,
    outside: Option<&Client>,
    call: Call,
    page: &str,
    origin: &str,
    limit: usize,
) -> Result<Reply, String> {
    let kind = if call.xhr {
        Destination::Xhr
    } else {
        Destination::Fetch
    };
    let mut request = Request::new(&call.url, kind)
        .with_referrer(page)
        .with_method(&call.method);
    for (name, value) in &call.headers {
        request = request.with_header(name, value);
    }
    if let Some(body) = call.body {
        request = request.with_body(body);
    }
    let Some(outside) = outside else {
        if !call.credentials.same_origin() {
            request = request.with_credentials(Credentials::None);
        }
        let response = client.send(&request).await.map_err(|_| String::new())?;
        return read(response, limit, |name, _| !name.starts_with("set-cookie")).await;
    };

    let credentials = call.credentials.other_origins();
    request = request.with_credentials(if credentials {
        Credentials::OtherOrigin
    } else {
        Credentials::None
    });
    if call.mode == Mode::NoCors {
        let request = request.with_header("sec-fetch-mode", "no-cors");
        let response = outside.send(&request).await.map_err(|_| String::new())?;
        // The page learns that there was an answer, and nothing about it.
        return (!(300..400).contains(&response.status()))
            .then(|| Reply {
                status: response.status(),
                opaque: true,
                ..Reply::default()
            })
            .ok_or_else(String::new);
    }

    let blocked = |why: &str| {
        format!(
            "Access to {} from origin {origin} was blocked by CORS policy: {why}",
            call.url
        )
    };
    let mut unusual: Vec<String> = call
        .headers
        .iter()
        .filter(|(name, value)| !simple_header(name, value))
        .map(|(name, _)| name.to_ascii_lowercase())
        .collect();
    unusual.sort();
    if !unusual.is_empty() || !simple_method(&call.method) {
        let mut question = Request::new(&call.url, kind)
            .with_referrer(page)
            .with_method("OPTIONS")
            .with_credentials(Credentials::None)
            .with_header("Origin", origin)
            .with_header("Access-Control-Request-Method", &call.method);
        if !unusual.is_empty() {
            question = question.with_header("Access-Control-Request-Headers", unusual.join(","));
        }
        let answer = outside.send(&question).await.map_err(|_| String::new())?;
        readable(answer.headers(), origin, credentials)
            .and_then(|()| {
                if answer.is_ok() {
                    permitted(answer.headers(), &call.method, &unusual, credentials)
                } else {
                    Err("the preflight request was refused".into())
                }
            })
            .map_err(|why| blocked(&why))?;
    }
    let request = request.with_header("Origin", origin);
    let response = outside.send(&request).await.map_err(|_| String::new())?;
    readable(response.headers(), origin, credentials).map_err(|why| blocked(&why))?;
    let exposed = list(response.headers(), "access-control-expose-headers");
    let all = !credentials && exposed.iter().any(|name| name == "*");
    read(response, limit, |name, _| {
        !name.starts_with("set-cookie")
            && (all
                || READABLE.contains(&name)
                || exposed.iter().any(|shown| shown.eq_ignore_ascii_case(name)))
    })
    .await
}

async fn read(
    response: Response,
    limit: usize,
    shows: impl Fn(&str, &str) -> bool,
) -> Result<Reply, String> {
    let status = response.status();
    // Redirects are not followed, since each hop would need these checks.
    if (300..400).contains(&status) {
        return Err(String::new());
    }
    let headers = response
        .headers()
        .iter()
        .map(|(name, value)| (name.to_ascii_lowercase(), value.clone()))
        .filter(|(name, value)| shows(name, value))
        .collect();
    let mime = response.mime().unwrap_or_default().to_owned();
    let bytes = response
        .bytes(Some(limit))
        .await
        .map_err(|_| String::new())?;
    Ok(Reply {
        status,
        mime,
        headers,
        text: decode(&bytes),
        ..Reply::default()
    })
}

fn simple_method(method: &str) -> bool {
    matches!(method, "GET" | "HEAD" | "POST")
}

fn values<'a>(headers: &'a Headers, name: &'a str) -> impl Iterator<Item = &'a str> {
    headers
        .iter()
        .filter(move |(own, _)| own.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.trim())
}

/// The members of a comma-separated header.
fn list(headers: &Headers, name: &str) -> Vec<String> {
    values(headers, name)
        .flat_map(|value| value.split(','))
        .map(|item| item.trim().to_owned())
        .collect()
}

/// Whether the server lets `origin` read the response.
fn readable(headers: &Headers, origin: &str, credentials: bool) -> Result<(), String> {
    let mut allowed = values(headers, "access-control-allow-origin");
    match (allowed.next(), allowed.next()) {
        (None, _) => return Err("no Access-Control-Allow-Origin header".into()),
        (Some("*"), None) if !credentials => return Ok(()),
        (Some("*"), None) => {
            return Err("Access-Control-Allow-Origin may not be * with credentials".into());
        }
        (Some(value), None) if value == origin => {}
        _ => return Err("Access-Control-Allow-Origin names another origin".into()),
    }
    if credentials && !values(headers, "access-control-allow-credentials").eq(["true"]) {
        return Err("Access-Control-Allow-Credentials is not true".into());
    }
    Ok(())
}

/// Whether the answer to a preflight permits the request it asked about.
fn permitted(
    headers: &Headers,
    method: &str,
    unusual: &[String],
    credentials: bool,
) -> Result<(), String> {
    let methods = list(headers, "access-control-allow-methods");
    if !simple_method(method)
        && !methods
            .iter()
            .any(|allowed| allowed == method || (allowed == "*" && !credentials))
    {
        return Err(format!("method {method} is not allowed"));
    }
    let names = list(headers, "access-control-allow-headers");
    for name in unusual {
        // A wildcard does not cover this one, whoever asks.
        let any = !credentials && name != "authorization";
        if !names
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(name) || (allowed == "*" && any))
        {
            return Err(format!("header {name} is not allowed"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect()
    }

    #[test]
    fn a_response_is_readable_only_by_the_origin_it_names() {
        const ORIGIN: &str = "https://shop.test";
        const ALLOW: &str = "Access-Control-Allow-Origin";
        let with = ("Access-Control-Allow-Credentials", "true");
        for (pairs, plain, credentialed) in [
            (vec![], false, false),
            (vec![(ALLOW, "*")], true, false),
            (vec![(ALLOW, "*"), with], true, false),
            (vec![(ALLOW, ORIGIN)], true, false),
            (vec![(ALLOW, ORIGIN), with], true, true),
            (
                vec![(ALLOW, "https://shop.test.evil.test"), with],
                false,
                false,
            ),
            (
                vec![(ALLOW, "https://a.test, https://shop.test")],
                false,
                false,
            ),
            (vec![(ALLOW, ORIGIN), (ALLOW, ORIGIN), with], false, false),
            (vec![(ALLOW, "null"), with], false, false),
        ] {
            let headers = headers(&pairs);
            assert_eq!(
                readable(&headers, ORIGIN, false).is_ok(),
                plain,
                "{pairs:?}"
            );
            assert_eq!(
                readable(&headers, ORIGIN, true).is_ok(),
                credentialed,
                "{pairs:?}"
            );
        }
    }

    #[test]
    fn a_preflight_permits_what_it_lists() {
        let some = headers(&[
            ("access-control-allow-methods", "PUT, PATCH"),
            ("access-control-allow-headers", "X-One, authorization"),
        ]);
        let any = headers(&[
            ("access-control-allow-methods", "*"),
            ("access-control-allow-headers", "*"),
        ]);
        let ask = |headers: &Headers, method: &str, name: &str, credentials| {
            permitted(headers, method, &[name.to_owned()], credentials).is_ok()
        };
        assert!(ask(&some, "PUT", "x-one", true));
        assert!(ask(&some, "POST", "authorization", true));
        assert!(!ask(&some, "DELETE", "x-one", false));
        assert!(!ask(&some, "PUT", "x-two", false));
        assert!(ask(&any, "DELETE", "x-two", false));
        assert!(!ask(&any, "DELETE", "x-two", true));
        assert!(!ask(&any, "POST", "authorization", false));
    }
}
