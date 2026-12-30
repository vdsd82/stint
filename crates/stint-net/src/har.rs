//! Writing down what a session asked and was told, as an HTTP Archive
//! (HAR 1.2), and answering a later one from that instead of the network.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::{Engine, engine::general_purpose::STANDARD};
use bytes::Bytes;
use serde_json::{Value, json};
use url::Url;

use crate::error::{ErrorKind, NetError};
use crate::request::Request;
use crate::response::Head;
use crate::watch::{Changes, Ending, Verdict, Watch};

/// The most of all bodies together that is written down.
const MAX_BODIES: usize = 256 << 20;
/// The most redirects one recorded answer leads through.
const MAX_REDIRECTS: usize = 20;

/// A record of requests. Clones share it.
#[derive(Clone, Debug, Default)]
pub struct Recording(Arc<Mutex<Recorded>>);

/// Two are the same when they share what they hold.
impl PartialEq for Recording {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for Recording {}

#[derive(Debug, Default)]
struct Recorded {
    entries: Vec<Entry>,
    bodies: usize,
}

#[derive(Debug)]
struct Entry {
    at: SystemTime,
    since: Instant,
    took: Duration,
    /// Until its head came.
    waited: Duration,
    request: Value,
    response: Value,
}

fn lock(recorded: &Mutex<Recorded>) -> MutexGuard<'_, Recorded> {
    recorded.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A moment as ISO 8601 has it, in UTC.
fn iso(at: SystemTime) -> String {
    let since = at.duration_since(UNIX_EPOCH).unwrap_or_default();
    let (days, clock) = (since.as_secs() / 86_400, since.as_secs() % 86_400);
    // Days in eras of 400 years, each beginning on the first of March.
    let days = days + 719_468;
    let (era, day) = (days / 146_097, days % 146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let of_year = day - (365 * year + year / 4 - year / 100);
    let month = (5 * of_year + 2) / 153;
    let date = of_year - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    format!(
        "{:04}-{month:02}-{date:02}T{:02}:{:02}:{:02}.{:03}Z",
        era * 400 + year + u64::from(month < 3),
        clock / 3600,
        clock / 60 % 60,
        clock % 60,
        since.subsec_millis()
    )
}

fn pairs(list: &[(String, String)]) -> Value {
    list.iter()
        .map(|(name, value)| json!({"name":name,"value":value}))
        .collect()
}

fn of<'a>(headers: &'a [(String, String)], wanted: &str) -> &'a str {
    let mut headers = headers.iter();
    let found = headers.find(|(name, _)| name.eq_ignore_ascii_case(wanted));
    found.map_or("", |(_, value)| value)
}

fn asked(request: &Request, headers: &[(String, String)]) -> Value {
    let query: Vec<(String, String)> = Url::parse(request.url())
        .map(|url| url.query_pairs().into_owned().collect())
        .unwrap_or_default();
    let mut asked = json!({"method":request.method(),"url":request.url(),"httpVersion":"HTTP/1.1",
        "cookies":[],"headers":pairs(headers),"queryString":pairs(&query),
        "headersSize":-1,"bodySize":request.data().map_or(0, Bytes::len)});
    if let Some(data) = request.data() {
        asked["postData"] = json!({"mimeType":of(headers, "content-type"),
            "text":String::from_utf8_lossy(data)});
    }
    asked
}

impl Watch for Recording {
    fn before<'a>(
        &'a self,
        request: &'a Request,
        headers: &'a [(String, String)],
    ) -> Pin<Box<dyn Future<Output = (u64, Verdict)> + Send + 'a>> {
        let mut recorded = lock(&self.0);
        let id = recorded.entries.len() as u64;
        recorded.entries.push(Entry {
            at: SystemTime::now(),
            since: Instant::now(),
            took: Duration::ZERO,
            waited: Duration::ZERO,
            request: asked(request, headers),
            // What it stays if nobody hears of it again.
            response: json!({"status":0,"statusText":"","httpVersion":"","cookies":[],"headers":[],
                "content":{"size":0,"mimeType":""},"redirectURL":"","headersSize":-1,"bodySize":-1}),
        });
        Box::pin(std::future::ready((
            id,
            Verdict::Continue(Changes::default()),
        )))
    }

    fn after(&self, id: u64, _: &Request, ending: Ending<'_>) {
        let mut recorded = lock(&self.0);
        let recorded = &mut *recorded;
        let Some(entry) = recorded.entries.get_mut(id as usize) else {
            return;
        };
        entry.took = entry.since.elapsed();
        let response = &mut entry.response;
        match ending {
            Ending::Answered {
                url,
                status,
                headers,
                ..
            } => {
                entry.waited = entry.took;
                response["status"] = json!(status);
                response["httpVersion"] = json!("HTTP/1.1");
                response["headers"] = pairs(headers);
                response["content"]["mimeType"] = json!(of(headers, "content-type"));
                // Where it was answered in the end, after redirects.
                if entry.request["url"] != url {
                    response["_url"] = json!(url);
                }
            }
            Ending::Finished(Some(body)) => {
                response["bodySize"] = json!(body.len());
                response["content"]["size"] = json!(body.len());
                recorded.bodies += body.len();
                if recorded.bodies > MAX_BODIES {
                    response["content"]["comment"] = json!("Left out: the record is full");
                } else if let Ok(text) = std::str::from_utf8(body) {
                    response["content"]["text"] = json!(text);
                } else {
                    response["content"]["text"] = json!(STANDARD.encode(body));
                    response["content"]["encoding"] = json!("base64");
                }
            }
            Ending::Finished(None) => {
                response["content"]["comment"] = json!("Left out: it was too large");
            }
            Ending::Failed(error) => response["_error"] = json!(error.to_string()),
        }
    }
}

impl Recording {
    /// What was recorded so far, as a HAR.
    pub fn har(&self) -> Value {
        let recorded = lock(&self.0);
        let entries: Vec<Value> = recorded
            .entries
            .iter()
            .map(|entry| {
                let ms = |time: Duration| (time.as_secs_f64() * 1e6).round() / 1e3;
                json!({"startedDateTime":iso(entry.at),"time":ms(entry.took),
                    "request":entry.request,"response":entry.response,"cache":{},
                    "timings":{"send":0,"wait":ms(entry.waited),
                        "receive":ms(entry.took.saturating_sub(entry.waited))}})
            })
            .collect();
        json!({"log":{"version":"1.2",
            "creator":{"name":"Stint","version":env!("CARGO_PKG_VERSION")},"entries":entries}})
    }

    /// How many requests were made.
    pub fn len(&self) -> usize {
        lock(&self.0).entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Answers from a recording, for a session without a network. Clones share
/// it, and how far they are in it.
#[derive(Clone, Debug)]
pub struct Replay(Arc<Mutex<HashMap<String, Answers>>>);

impl PartialEq for Replay {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for Replay {}

/// What a request was answered with, in turn.
#[derive(Debug, Default)]
struct Answers {
    given: usize,
    list: Vec<(Head, Bytes, Option<String>)>,
}

/// What a request is found by.
fn key(method: &str, url: &str, body: &str) -> String {
    let url = Url::parse(url).map_or_else(
        |_| url.to_owned(),
        |mut url| {
            url.set_fragment(None);
            url.into()
        },
    );
    format!("{method} {url}\n{body}")
}

impl Replay {
    /// Read a HAR, of Stint or of another browser.
    pub fn parse(text: &str) -> Result<Self, String> {
        let har: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        let entries = har["log"]["entries"]
            .as_array()
            .ok_or("It is not a HAR: it has no log.entries")?;
        let mut answers: HashMap<String, Answers> = HashMap::new();
        for entry in entries {
            let (request, response) = (&entry["request"], &entry["response"]);
            let (Some(method), Some(url)) = (request["method"].as_str(), request["url"].as_str())
            else {
                continue;
            };
            let status = response["status"].as_u64().unwrap_or(0);
            // One that never was answered.
            if !(100..600).contains(&status) {
                continue;
            }
            let content = &response["content"];
            let text = content["text"].as_str().unwrap_or("");
            let body = if content["encoding"] == "base64" {
                STANDARD.decode(text).map_err(|e| format!("{url}: {e}"))?
            } else {
                text.as_bytes().to_vec()
            };
            let mut head = Head {
                status: status as u16,
                headers: Vec::new(),
                url: response["_url"].as_str().unwrap_or(url).to_owned(),
                http_version: "1.1",
            };
            for header in response["headers"].as_array().into_iter().flatten() {
                if let (Some(name), Some(value)) =
                    (header["name"].as_str(), header["value"].as_str())
                    // The body is written down as it was read.
                    && !["content-encoding", "content-length", "transfer-encoding"]
                        .iter()
                        .any(|own| name.eq_ignore_ascii_case(own))
                    && !name.starts_with(':')
                {
                    head.headers
                        .push((name.to_ascii_lowercase(), value.to_owned()));
                }
            }
            let next = response["redirectURL"].as_str().filter(|to| !to.is_empty());
            let next = next
                .filter(|_| (300..400).contains(&status))
                .and_then(|to| Url::parse(url).ok()?.join(to).ok())
                .map(String::from);
            let sent = request["postData"]["text"].as_str().unwrap_or("");
            let found = answers.entry(key(method, url, sent)).or_default();
            found.list.push((head, Bytes::from(body), next));
        }
        Ok(Self(Arc::new(Mutex::new(answers))))
    }

    /// What the request was answered with: each time the next answer to it,
    /// and the last one from then on.
    pub(crate) fn answer(&self, request: &Request) -> Result<(Head, Bytes), NetError> {
        let mut answers = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let body = request.data().map(|data| String::from_utf8_lossy(data));
        let mut wanted = key(request.method(), request.url(), &body.unwrap_or_default());
        for _ in 0..=MAX_REDIRECTS {
            let Some(found) = answers.get_mut(&wanted) else {
                break;
            };
            let at = found.given.min(found.list.len() - 1);
            found.given += 1;
            let (head, body, next) = found.list[at].clone();
            match next {
                Some(next) => wanted = key("GET", &next, ""),
                None => return Ok((head, body)),
            }
        }
        Err(NetError::new(
            ErrorKind::Blocked,
            format!("{} is not in the recording", request.url()),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Destination;

    #[test]
    fn moments_are_written_as_iso_8601() {
        let at = |secs| iso(UNIX_EPOCH + Duration::from_millis(secs));
        assert_eq!(at(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(at(951_827_696_789), "2000-02-29T12:34:56.789Z");
        assert_eq!(at(1_798_675_199_000), "2026-12-30T23:59:59.000Z");
    }

    #[test]
    fn a_recording_of_another_browser_is_followed_through_its_redirects() {
        let har = json!({"log":{"entries":[
            {"request":{"method":"GET","url":"http://a.test/"},
             "response":{"status":302,"redirectURL":"/there","headers":[],"content":{}}},
            {"request":{"method":"GET","url":"http://a.test/there"},
             "response":{"status":200,"headers":[{"name":"Content-Encoding","value":"gzip"},
                {"name":"X-One","value":"1"}],"content":{"text":"aGk=","encoding":"base64"}}},
            {"request":{"method":"GET","url":"http://a.test/there"},
             "response":{"status":200,"headers":[],"content":{"text":"again"}}},
            {"request":{"method":"GET","url":"http://a.test/never"},
             "response":{"status":0,"headers":[],"content":{}}}]}});
        let replay = Replay::parse(&har.to_string()).unwrap();
        let ask = |url: &str| replay.answer(&Request::new(url, Destination::Document));
        let (head, body) = ask("http://a.test/#top").unwrap();
        assert_eq!(
            (head.url.as_str(), &body[..]),
            ("http://a.test/there", &b"hi"[..])
        );
        assert_eq!(head.headers, [("x-one".to_owned(), "1".to_owned())]);
        for _ in 0..2 {
            assert_eq!(&ask("http://a.test/there").unwrap().1[..], b"again");
        }
        assert!(ask("http://a.test/never").is_err());
        assert!(Replay::parse("{}").is_err());
    }
}
