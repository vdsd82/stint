//! The client's pipeline end to end, against a server that counts what it
//! is asked: answers that are kept are not asked for again, a host's
//! `robots.txt` is obeyed, requests to a host are spaced, and identical
//! requests on their way together share one download.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use stint_net::{Client, ClientOptions, Destination, ErrorKind, Identity, Request};

/// What the site says for `robots.txt`: its status and body.
type Robots = Arc<Mutex<(u16, String)>>;

/// A server on 127.0.0.1 that counts each request by path.
struct Site {
    origin: String,
    hits: Arc<Mutex<HashMap<String, usize>>>,
}

impl Site {
    /// How many times a path was asked for.
    fn hits(&self, path: &str) -> usize {
        self.hits.lock().unwrap().get(path).copied().unwrap_or(0)
    }

    async fn start(robots: Robots) -> Self {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let hits = Arc::new(Mutex::new(HashMap::new()));
        let counted = Arc::clone(&hits);
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let (hits, robots) = (Arc::clone(&counted), Arc::clone(&robots));
                tokio::spawn(async move {
                    let mut buffer = Vec::new();
                    let mut chunk = [0u8; 2048];
                    loop {
                        // One request head at a time; nothing is sent in a body.
                        while !buffer.windows(4).any(|window| window == b"\r\n\r\n") {
                            let read = stream.read(&mut chunk).await.unwrap_or(0);
                            if read == 0 {
                                return;
                            }
                            buffer.extend_from_slice(&chunk[..read]);
                        }
                        let end = buffer
                            .windows(4)
                            .position(|window| window == b"\r\n\r\n")
                            .unwrap();
                        let head = String::from_utf8_lossy(&buffer[..end]).into_owned();
                        buffer.drain(..end + 4);
                        let mut lines = head.lines();
                        let path = lines
                            .next()
                            .unwrap_or_default()
                            .split(' ')
                            .nth(1)
                            .unwrap_or("/")
                            .to_owned();
                        let headers: Vec<(String, String)> = lines
                            .filter_map(|line| line.split_once(':'))
                            .map(|(name, value)| {
                                (name.trim().to_ascii_lowercase(), value.trim().to_owned())
                            })
                            .collect();
                        *hits.lock().unwrap().entry(path.clone()).or_insert(0) += 1;
                        let served = hits.lock().unwrap()[&path];
                        let (status, headers_out, body) =
                            answer(&path, served, &headers, &robots).await;
                        let mut out = format!("HTTP/1.1 {status} X\r\n");
                        for (name, value) in headers_out {
                            out.push_str(&format!("{name}: {value}\r\n"));
                        }
                        out.push_str(&format!(
                            "content-length: {}\r\nconnection: keep-alive\r\n\r\n",
                            body.len()
                        ));
                        if stream.write_all(out.as_bytes()).await.is_err()
                            || stream.write_all(body.as_bytes()).await.is_err()
                        {
                            return;
                        }
                    }
                });
            }
        });
        Self { origin, hits }
    }
}

/// What the site answers, by path, the `n`th time it is asked.
async fn answer(
    path: &str,
    served: usize,
    asked: &[(String, String)],
    robots: &Robots,
) -> (u16, Vec<(&'static str, String)>, String) {
    match path {
        "/robots.txt" => {
            let (status, text) = robots.lock().unwrap().clone();
            (status, vec![("content-type", "text/plain".into())], text)
        }
        // Long enough for others to ask for the same while it is on its way.
        "/slow" => {
            tokio::time::sleep(Duration::from_millis(300)).await;
            (200, vec![], format!("slow {served}"))
        }
        // Kept for a minute.
        "/page" => (
            200,
            vec![("cache-control", "max-age=60".into())],
            format!("page {served}"),
        ),
        // Kept only to be asked about.
        "/check"
            if asked
                .iter()
                .any(|(name, value)| name == "if-none-match" && value == "\"v1\"") =>
        {
            (304, vec![], String::new())
        }
        "/check" => (
            200,
            vec![
                ("cache-control", "no-cache".into()),
                ("etag", "\"v1\"".into()),
            ],
            format!("checked {served}"),
        ),
        // As a proxy is asked, for a page that leads to this machine.
        "http://leads.example/in" => (
            302,
            vec![("location", "http://127.0.0.1:9/secret".into())],
            String::new(),
        ),
        "http://leads.example/" => (200, vec![], "outside".into()),
        "/mine" => (
            200,
            vec![("cache-control", "private, max-age=60".into())],
            format!("mine {served}"),
        ),
        "/never" => (
            200,
            vec![("cache-control", "no-store".into())],
            format!("never {served}"),
        ),
        _ => (404, vec![], format!("missing {served}")),
    }
}

fn no_robots() -> Robots {
    Arc::new(Mutex::new((404, String::new())))
}

fn a_client(options: ClientOptions) -> Client {
    Client::new(
        Identity::honest(),
        &ClientOptions {
            proxy: stint_net::ProxySetting::None,
            ..options
        },
    )
    .unwrap()
}

async fn body(response: stint_net::Response) -> String {
    String::from_utf8(response.bytes(Some(1 << 20)).await.unwrap()).unwrap()
}

fn get(url: &str) -> Request {
    Request::new(url, Destination::Document)
}

#[tokio::test]
async fn a_public_client_reaches_nothing_of_this_machine() {
    let site = Site::start(no_robots()).await;
    let client = a_client(ClientOptions {
        public_only: true,
        ..ClientOptions::default()
    });
    let named = site.origin.replace("127.0.0.1", "localhost");
    for origin in [&site.origin, &named] {
        let error = client.send(&get(&format!("{origin}/page"))).await;
        assert_eq!(error.unwrap_err().kind(), ErrorKind::Blocked);
    }
    assert_eq!(site.hits("/page"), 0);
    // A proxy the caller chose may be anywhere, but leads nowhere private.
    let through = Client::new(
        Identity::honest(),
        &ClientOptions {
            public_only: true,
            proxy: stint_net::ProxySetting::Url(site.origin.clone()),
            ..ClientOptions::default()
        },
    )
    .unwrap();
    let outside = through.send(&get("http://leads.example/")).await.unwrap();
    assert_eq!(body(outside).await, "outside");
    let error = through.send(&get("http://leads.example/in")).await;
    let error = error.unwrap_err().to_string();
    assert!(error.contains("redirect"), "{error}");
    assert_eq!(site.hits("http://127.0.0.1:9/secret"), 0);
}

#[tokio::test]
async fn a_directory_keeps_answers_for_the_next_client_but_nobodys_own() {
    let site = Site::start(no_robots()).await;
    let dir = std::env::temp_dir().join(format!("stint-cache-{}", std::process::id()));
    let new = || {
        a_client(ClientOptions {
            cache_dir: Some(dir.clone()),
            ..ClientOptions::default()
        })
    };
    let ask = async |client: &Client, path: &str| {
        let url = format!("{}{path}", site.origin);
        body(client.send(&get(&url)).await.unwrap()).await
    };
    let first = new();
    for (path, answer) in [
        ("/page", "page 1"),
        ("/check", "checked 1"),
        ("/mine", "mine 1"),
    ] {
        assert_eq!(ask(&first, path).await, answer);
    }
    let next = new();
    assert_eq!(ask(&next, "/page").await, "page 1");
    assert_eq!(ask(&next, "/check").await, "checked 1");
    assert_eq!(site.hits("/check"), 2, "it was asked about");
    assert_eq!(ask(&next, "/mine").await, "mine 2");
    // What a session with a login is told stays with it.
    let known = new();
    let slow = format!("{}/page", site.origin);
    known.cookies().unwrap().set_from_script(&slow, "login=1");
    let anew = get(&slow).with_header("cache-control", "no-cache");
    assert_eq!(body(known.send(&anew).await.unwrap()).await, "page 2");
    assert_eq!(ask(&new(), "/page").await, "page 1");
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_recording_answers_in_place_of_the_network() {
    let site = Site::start(no_robots()).await;
    let record = stint_net::Recording::default();
    let client = a_client(ClientOptions {
        cache: false,
        record: Some(record.clone()),
        ..ClientOptions::default()
    });
    let page = get(&format!("{}/page?a=1&b=%20", site.origin));
    let page = page.with_header("x-asked", "yes");
    for answer in ["missing 1", "missing 2"] {
        assert_eq!(body(client.send(&page).await.unwrap()).await, answer);
    }
    let har = record.har();
    let entry = &har["log"]["entries"][0];
    assert_eq!(entry["request"]["queryString"][1]["value"], " ");
    assert_eq!(entry["response"]["status"], 404);
    assert_eq!(entry["response"]["content"]["text"], "missing 1");
    assert!(entry["request"]["headers"].to_string().contains("x-asked"));

    let again = a_client(ClientOptions {
        cache: false,
        replay: Some(stint_net::Replay::parse(&har.to_string()).unwrap()),
        ..ClientOptions::default()
    });
    for answer in ["missing 1", "missing 2", "missing 2"] {
        assert_eq!(body(again.send(&page).await.unwrap()).await, answer);
    }
    let other = again.send(&get(&format!("{}/other", site.origin))).await;
    assert_eq!(other.unwrap_err().kind(), ErrorKind::Blocked);
    assert_eq!(site.hits("/page?a=1&b=%20"), 2);
}

#[tokio::test]
async fn a_list_refuses_what_a_page_asks_for() {
    let site = Site::start(no_robots()).await;
    let client = a_client(ClientOptions {
        blocklist: stint_net::Blocklist::parse(["/page$script"]),
        ..ClientOptions::default()
    });
    let url = format!("{}/page", site.origin);
    client.send(&get(&url)).await.unwrap();
    let script = Request::new(&url, Destination::Script);
    let error = client.send(&script).await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Blocked);
    assert!(error.to_string().contains("/page$script"), "{error}");
}

#[tokio::test]
async fn a_fresh_answer_is_not_asked_for_again() {
    let site = Site::start(no_robots()).await;
    let client = a_client(ClientOptions::default());
    let page = format!("{}/page", site.origin);
    assert_eq!(
        body(client.send(&get(&page)).await.unwrap()).await,
        "page 1"
    );
    // The answer was had once; the second ask is answered from what is kept.
    assert_eq!(
        body(client.send(&get(&page)).await.unwrap()).await,
        "page 1"
    );
    assert_eq!(site.hits("/page"), 1);
    assert_eq!(client.cached(), 1);
    // Asking again with `no-cache` is asking the server.
    let again = get(&page).with_header("Cache-Control", "no-cache");
    assert_eq!(body(client.send(&again).await.unwrap()).await, "page 2");
    assert_eq!(site.hits("/page"), 2);
    // Nothing kept may be kept: every ask is the server's.
    let never = format!("{}/never", site.origin);
    client.send(&get(&never)).await.unwrap();
    client.send(&get(&never)).await.unwrap();
    assert_eq!(site.hits("/never"), 2);
    assert_eq!(client.cached(), 1);
    // A client that keeps nothing asks every time, as clones share nothing
    // with it.
    let fresh = a_client(ClientOptions::default());
    client.send(&get(&never)).await.unwrap();
    assert_eq!(fresh.cached(), 0);
    let without = a_client(ClientOptions {
        cache: false,
        ..ClientOptions::default()
    });
    client.send(&get(&page)).await.unwrap();
    without.send(&get(&page)).await.unwrap();
    without.send(&get(&page)).await.unwrap();
    assert_eq!(site.hits("/page"), 4);
    assert_eq!(without.cached(), 0);
}

#[tokio::test]
async fn a_stale_answer_is_asked_about_and_kept() {
    let site = Site::start(no_robots()).await;
    let client = a_client(ClientOptions::default());
    let check = format!("{}/check", site.origin);
    assert_eq!(
        body(client.send(&get(&check)).await.unwrap()).await,
        "checked 1"
    );
    // `no-cache` keeps the answer only to ask whether it still stands.
    assert_eq!(
        body(client.send(&get(&check)).await.unwrap()).await,
        "checked 1"
    );
    assert_eq!(site.hits("/check"), 2);
    // And when the server says it does, the answer is the one kept.
    assert_eq!(client.cached(), 1);
    assert_eq!(
        body(client.send(&get(&check)).await.unwrap()).await,
        "checked 1"
    );
    assert_eq!(site.hits("/check"), 3);
}

#[tokio::test]
async fn what_robots_txt_refuses_is_not_asked_for() {
    let rules = Arc::new(Mutex::new((
        200,
        "User-agent: *\nDisallow: /private\nCrawl-delay: 0.3\n".to_owned(),
    )));
    let site = Site::start(Arc::clone(&rules)).await;
    let client = a_client(ClientOptions {
        robots: true,
        ..ClientOptions::default()
    });
    let public = format!("{}/public", site.origin);
    client.send(&get(&public)).await.unwrap();
    // The file is asked for once, before anything else.
    assert_eq!(site.hits("/robots.txt"), 1);
    assert_eq!(site.hits("/public"), 1);
    let refused = client
        .send(&get(&format!("{}/private/x", site.origin)))
        .await
        .expect_err("refused");
    assert_eq!(refused.kind(), ErrorKind::Robots);
    assert!(
        refused.message().contains("/robots.txt does not allow"),
        "{}",
        refused.message()
    );
    assert_eq!(site.hits("/private/x"), 0);
    // The file itself is always asked for.
    client
        .send(&get(&format!("{}/robots.txt", site.origin)))
        .await
        .unwrap();
    assert_eq!(site.hits("/robots.txt"), 2);
    // Without the option, nothing is refused and no file is read.
    let free = a_client(ClientOptions::default());
    free.send(&get(&format!("{}/private/y", site.origin)))
        .await
        .unwrap();
    assert_eq!(site.hits("/private/y"), 1);
    assert_eq!(site.hits("/robots.txt"), 2);
}

#[tokio::test]
async fn what_a_host_says_of_waiting_counts() {
    let rules = Arc::new(Mutex::new((
        200,
        "User-agent: *\nCrawl-delay: 0.2\n".to_owned(),
    )));
    let site = Site::start(rules).await;
    let client = a_client(ClientOptions {
        robots: true,
        ..ClientOptions::default()
    });
    let page = format!("{}/any", site.origin);
    // The file itself is not waited for; what follows is, each after the
    // last by the delay.
    client
        .send(&get(&format!("{}/robots.txt", site.origin)))
        .await
        .unwrap();
    let started = Instant::now();
    for _ in 0..3 {
        client.send(&get(&page)).await.unwrap();
    }
    assert!(
        started.elapsed() >= Duration::from_millis(400),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn requests_to_a_host_are_spaced() {
    let site = Site::start(no_robots()).await;
    let client = a_client(ClientOptions {
        rate_limit: Some(Duration::from_millis(150)),
        ..ClientOptions::default()
    });
    let page = format!("{}/any", site.origin);
    let started = Instant::now();
    let mut on_the_way = Vec::new();
    for at in 0..3 {
        // Different addresses, so that no answer is kept for another.
        let (client, request) = (client.clone(), get(&format!("{page}/{at}")));
        on_the_way.push(tokio::spawn(async move { client.send(&request).await }));
    }
    for on_the_way in on_the_way {
        on_the_way.await.unwrap().unwrap();
    }
    assert!(
        started.elapsed() >= Duration::from_millis(300),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn the_same_request_on_its_way_together_is_one_download() {
    let rules = Arc::new(Mutex::new((200, "User-agent: *\nAllow: /\n".to_owned())));
    let site = Site::start(rules).await;
    let slow = format!("{}/slow", site.origin);
    let client = a_client(ClientOptions {
        robots: false,
        cache: false,
        ..ClientOptions::default()
    });
    let one = tokio::spawn({
        let client = client.clone();
        let slow = slow.clone();
        async move { body(client.send(&get(&slow)).await.unwrap()).await }
    });
    let two = tokio::spawn({
        let client = client.clone();
        let slow = slow.clone();
        async move { body(client.send(&get(&slow)).await.unwrap()).await }
    });
    let three = tokio::spawn({
        let client = client.clone();
        let slow = slow.clone();
        async move { body(client.send(&get(&slow)).await.unwrap()).await }
    });
    let (one, two, three) = (one.await.unwrap(), two.await.unwrap(), three.await.unwrap());
    assert_eq!(one, "slow 1");
    assert_eq!(two, "slow 1");
    assert_eq!(three, "slow 1");
    assert_eq!(site.hits("/slow"), 1);
}

#[tokio::test]
async fn a_leader_that_gives_up_leaves_no_one_waiting() {
    let site = Site::start(no_robots()).await;
    let client = a_client(ClientOptions {
        cache: false,
        ..ClientOptions::default()
    });
    let slow = format!("{}/slow", site.origin);
    let leader = tokio::spawn({
        let client = client.clone();
        let slow = slow.clone();
        async move { client.send(&get(&slow)).await }
    });
    // Let it be on its way, then give it up before its answer has a head.
    tokio::time::sleep(Duration::from_millis(100)).await;
    leader.abort();
    let follower = tokio::time::timeout(Duration::from_secs(5), client.send(&get(&slow)))
        .await
        .expect("not left waiting")
        .unwrap();
    assert!(
        body(follower).await.starts_with("slow "),
        "{}",
        site.hits("/slow")
    );
    assert_eq!(site.hits("/slow"), 2);
}
