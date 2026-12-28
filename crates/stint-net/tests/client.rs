//! The client against the local fixture server.

use std::collections::BTreeMap;
use std::time::Duration;

use stint_net::{
    Browser, Client, ClientOptions, Destination, ErrorKind, Identity, Platform, ProxySetting,
    Request,
};
use stint_testing::{FixtureServer, Route};

/// The fixture server is next door: a proxy from the environment would only
/// stand in the way.
fn direct() -> ClientOptions {
    ClientOptions {
        proxy: ProxySetting::None,
        ..ClientOptions::default()
    }
}

fn honest() -> Client {
    Client::new(Identity::honest(), &direct()).expect("client")
}

async fn server() -> FixtureServer {
    FixtureServer::start(vec![
        ("/page", Route::html("<p>hi</p>")),
        ("/headers", Route::EchoHeaders),
        (
            "/login",
            Route::SetCookie {
                cookie: "session=1; Path=/".to_owned(),
            },
        ),
        (
            "/hop",
            Route::Redirect {
                location: "/page".to_owned(),
                status: 302,
            },
        ),
        (
            "/loop-a",
            Route::Redirect {
                location: "/loop-b".to_owned(),
                status: 302,
            },
        ),
        (
            "/loop-b",
            Route::Redirect {
                location: "/loop-a".to_owned(),
                status: 302,
            },
        ),
        ("/slow", Route::Delay { milliseconds: 400 }),
        ("/big", Route::html(&"x".repeat(10_000))),
        (
            "/stream",
            Route::Chunked {
                content_type: "text/plain",
                chunks: vec![(0, b"ab".to_vec()), (10, b"cd".to_vec())],
            },
        ),
        (
            "/trickle",
            Route::Chunked {
                content_type: "text/plain",
                chunks: vec![(0, b"a".to_vec()), (5_000, b"b".to_vec())],
            },
        ),
    ])
    .await
    .expect("server")
}

/// The headers the server saw for a request.
async fn echoed(client: &Client, request: &Request) -> Vec<(String, String)> {
    let response = client.send(request).await.expect("sent");
    assert_eq!(response.status(), 200);
    let text = response.bytes(None).await.expect("body");
    String::from_utf8(text)
        .expect("utf-8")
        .lines()
        .map(|line| {
            let (name, value) = line.split_once(':').expect("name: value");
            (name.to_owned(), value.to_owned())
        })
        .collect()
}

async fn echoed_map(client: &Client, request: &Request) -> BTreeMap<String, String> {
    echoed(client, request).await.into_iter().collect()
}

#[tokio::test]
async fn reads_a_body_in_chunks() {
    let server = server().await;
    let client = honest();
    let request = Request::new(server.url("/stream"), Destination::Document);
    let mut response = client.send(&request).await.expect("sent");
    assert_eq!(response.status(), 200);
    assert_eq!(response.mime(), Some("text/plain"));
    assert_eq!(response.http_version(), "1.1");
    let mut body = Vec::new();
    while let Some(chunk) = response.body_mut().chunk().await {
        body.extend_from_slice(&chunk.expect("chunk"));
    }
    assert_eq!(body, b"abcd");
    server.stop();
}

#[tokio::test]
async fn the_honest_identity_says_so() {
    let server = server().await;
    let client = honest();
    let request = Request::new(server.url("/headers"), Destination::Document);
    let headers = echoed_map(&client, &request).await;
    assert_eq!(headers["user-agent"], Identity::honest().user_agent());
    assert!(headers["user-agent"].starts_with("Stint/"), "{headers:?}");
    assert!(!headers.contains_key("sec-ch-ua"), "{headers:?}");
    assert_eq!(
        headers["accept"],
        "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"
    );
    assert_eq!(headers["sec-fetch-dest"], "document");
    assert_eq!(headers["sec-fetch-mode"], "navigate");
    assert_eq!(headers["sec-fetch-site"], "none");
    assert_eq!(headers["accept-language"], "en-US,en;q=0.9");
    assert!(!headers.contains_key("referer"), "{headers:?}");
    server.stop();
}

#[tokio::test]
async fn a_script_carries_its_destination_and_referrer() {
    let server = server().await;
    let client = honest();
    let page = server.url("/page");
    let request =
        Request::new(server.url("/headers"), Destination::Script).with_referrer(page.clone());
    let headers = echoed_map(&client, &request).await;
    assert_eq!(headers["accept"], "*/*");
    assert_eq!(headers["sec-fetch-dest"], "script");
    assert_eq!(headers["sec-fetch-mode"], "no-cors");
    assert_eq!(headers["sec-fetch-site"], "same-origin");
    assert_eq!(headers["referer"], page);

    let elsewhere = "https://elsewhere.example/a/b?c=d#e";
    let request =
        Request::new(server.url("/headers"), Destination::Script).with_referrer(elsewhere);
    let headers = echoed_map(&client, &request).await;
    assert_eq!(headers["sec-fetch-site"], "cross-site");
    assert_eq!(headers["referer"], "https://elsewhere.example/");
    server.stop();
}

#[tokio::test]
async fn emulated_identities_present_as_their_browser() {
    let server = server().await;
    let cases = [
        (Browser::Chrome, Platform::Windows, "Chrome/", "Windows NT"),
        (Browser::Firefox, Platform::Linux, "Firefox/", "Linux"),
        (Browser::Safari, Platform::Macos, "Safari/", "Macintosh"),
    ];
    for (browser, platform, browser_marker, platform_marker) in cases {
        let identity = Identity::emulated(browser, platform);
        let client = Client::new(identity.clone(), &direct()).expect("client");
        let request = Request::new(server.url("/headers"), Destination::Document);
        let lines = echoed(&client, &request).await;
        let user_agents: Vec<_> = lines
            .iter()
            .filter(|(name, _)| name == "user-agent")
            .map(|(_, value)| value.as_str())
            .collect();
        assert_eq!(user_agents, [identity.user_agent().as_ref()], "{browser:?}");
        let agent = user_agents[0];
        assert!(agent.contains(browser_marker), "{browser:?}: {agent}");
        assert!(agent.contains(platform_marker), "{browser:?}: {agent}");
        assert!(agent.starts_with("Mozilla/5.0"), "{browser:?}: {agent}");
        let headers: BTreeMap<_, _> = lines.into_iter().collect();
        assert_eq!(headers["sec-fetch-dest"], "document", "{browser:?}");
        match browser {
            Browser::Chrome => {
                assert!(
                    headers["sec-ch-ua"].contains("Google Chrome"),
                    "{headers:?}"
                );
                assert!(
                    headers["sec-ch-ua-platform"].contains("Windows"),
                    "{headers:?}"
                );
                // A navigation keeps the profile's own `Accept`.
                assert!(headers["accept"].contains("image/avif"), "{headers:?}");
            }
            Browser::Firefox => assert!(!headers.contains_key("sec-ch-ua"), "{headers:?}"),
            _ => {}
        }
        // Any other destination chooses its own `Accept`.
        let request = Request::new(server.url("/headers"), Destination::Script);
        let headers = echoed_map(&client, &request).await;
        assert_eq!(headers["accept"], "*/*", "{browser:?}");
    }
    server.stop();
}

#[tokio::test]
async fn a_user_agent_of_our_own_replaces_the_profile() {
    let server = server().await;
    let agent = "ExampleBot/1.0 (+https://example.com/bot)";
    let identity = Identity::emulated(Browser::Chrome, Platform::Macos).with_user_agent(agent);
    let client = Client::new(identity, &direct()).expect("client");
    let request = Request::new(server.url("/headers"), Destination::Document);
    let lines = echoed(&client, &request).await;
    let user_agents: Vec<_> = lines
        .iter()
        .filter(|(name, _)| name == "user-agent")
        .map(|(_, value)| value.as_str())
        .collect();
    assert_eq!(user_agents, [agent]);
    server.stop();
}

#[tokio::test]
async fn extra_headers_are_sent_and_a_request_can_insist() {
    let server = server().await;
    let mut identity = Identity::honest();
    identity
        .extra_headers
        .push(("x-stint-note".to_owned(), "testing".to_owned()));
    let client = Client::new(identity, &direct()).expect("client");
    let request = Request::new(server.url("/headers"), Destination::Script)
        .with_header("X-Probe", "one")
        .with_header("Accept-Language", "de-DE,de;q=0.9");
    let headers = echoed_map(&client, &request).await;
    assert_eq!(headers["x-stint-note"], "testing");
    assert_eq!(headers["x-probe"], "one");
    assert_eq!(headers["accept-language"], "de-DE,de;q=0.9");
    server.stop();
}

#[tokio::test]
async fn follows_redirects_to_the_final_url() {
    let server = server().await;
    let client = honest();
    let request = Request::new(server.url("/hop"), Destination::Document);
    let response = client.send(&request).await.expect("sent");
    assert_eq!(response.status(), 200);
    assert_eq!(response.url(), server.url("/page"));
    assert_eq!(response.bytes(None).await.expect("body"), b"<p>hi</p>");
    server.stop();
}

#[tokio::test]
async fn gives_up_on_redirect_loops() {
    let server = server().await;
    let client = honest();
    let request = Request::new(server.url("/loop-a"), Destination::Document);
    let error = client.send(&request).await.expect_err("loop");
    assert_eq!(error.kind(), ErrorKind::TooManyRedirects, "{error}");
    server.stop();
}

#[tokio::test]
async fn cookies_come_back_unless_asked_not_to() {
    let server = server().await;
    let client = honest();
    let request = Request::new(server.url("/login"), Destination::Document);
    let first = echoed_map(&client, &request).await;
    assert!(!first.contains_key("cookie"), "{first:?}");
    let second = echoed_map(&client, &request).await;
    assert_eq!(second["cookie"], "session=1");

    let options = ClientOptions {
        cookies: false,
        ..direct()
    };
    let client = Client::new(Identity::honest(), &options).expect("client");
    let request = Request::new(server.url("/login"), Destination::Document);
    let _ = echoed(&client, &request).await;
    let bare = echoed_map(&client, &request).await;
    assert!(!bare.contains_key("cookie"), "{bare:?}");
    server.stop();
}

#[tokio::test]
async fn refuses_what_it_cannot_fetch() {
    let client = honest();
    for url in ["ftp://example.com/x", "not a url", ""] {
        let error = client
            .send(&Request::new(url, Destination::Document))
            .await
            .expect_err(url);
        assert_eq!(error.kind(), ErrorKind::InvalidUrl, "{url:?}: {error}");
    }
    let error = client
        .send(&Request::new("http://127.0.0.1:1/", Destination::Document))
        .await
        .expect_err("closed port");
    assert_eq!(error.kind(), ErrorKind::Connect, "{error}");
}

#[tokio::test]
async fn times_out() {
    let server = server().await;
    let options = ClientOptions {
        timeout: Some(Duration::from_millis(100)),
        ..direct()
    };
    let client = Client::new(Identity::honest(), &options).expect("client");
    let request = Request::new(server.url("/slow"), Destination::Document);
    let error = client.send(&request).await.expect_err("slow");
    assert_eq!(error.kind(), ErrorKind::Timeout, "{error}");

    let options = ClientOptions {
        read_timeout: Some(Duration::from_millis(200)),
        ..direct()
    };
    let client = Client::new(Identity::honest(), &options).expect("client");
    let request = Request::new(server.url("/trickle"), Destination::Document);
    let error = client
        .send(&request)
        .await
        .expect("head")
        .bytes(None)
        .await
        .expect_err("trickle");
    assert_eq!(error.kind(), ErrorKind::Timeout, "{error}");
    server.stop();
}

#[tokio::test]
async fn refuses_bodies_past_the_limit() {
    let server = server().await;
    let client = honest();
    let request = Request::new(server.url("/big"), Destination::Document);
    let response = client.send(&request).await.expect("sent");
    let error = response.bytes(Some(1_000)).await.expect_err("too large");
    assert_eq!(error.kind(), ErrorKind::TooLarge, "{error}");
    server.stop();
}
