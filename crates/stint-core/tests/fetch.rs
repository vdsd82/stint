//! Loading pages end to end: from a local server to the document its
//! scripts leave behind, and to the stops that keep a page from holding
//! the engine.

use std::time::{Duration, Instant};

use stint_core::{Budget, LoadOutcome, LoadState, Options, load};
use stint_testing::{FixtureServer, Route};

/// A runtime for the network, and pages loaded through it on this thread,
/// as the engine asks: the thread that loads a page is the isolate's, and
/// must not be one of the runtime's.
struct Pages {
    runtime: tokio::runtime::Runtime,
}

impl Pages {
    fn new() -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("a runtime");
        Self { runtime }
    }

    /// A server on the runtime. It stops with the pages.
    fn server(&self, routes: Vec<(&str, Route)>) -> FixtureServer {
        self.runtime
            .block_on(FixtureServer::start(routes))
            .expect("the fixture server")
    }

    fn load(&self, url: &str, options: Options) -> LoadOutcome {
        load(self.runtime.handle(), url, &options)
    }
}

/// What the page said, one line an entry.
fn said(outcome: &LoadOutcome) -> Vec<&str> {
    outcome
        .console
        .iter()
        .map(|entry| entry.text.as_str())
        .collect()
}

/// A budget that cuts a script off after `ms`.
fn quick(ms: u64) -> Budget {
    Budget {
        script_time: Duration::from_millis(ms),
        ..Budget::default()
    }
}

#[test]
fn scripts_run_in_parser_order_and_see_what_was_parsed_so_far() {
    let pages = Pages::new();
    let server = pages.server(vec![(
        "/page",
        Route::html(
            r#"<html><body><p id="first">one</p>
<script>
  console.log("before:", document.querySelectorAll("p").length);
  document.getElementById("first").textContent = "changed";
  document.write('<p id="written">written</p>');
</script>
<p id="last">last</p>
<script>console.log("after:", document.querySelectorAll("p").length, !!document.getElementById("written"));</script>
</body></html>"#,
        ),
    )]);
    let outcome = pages.load(&server.url("/page"), Options::default());
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    assert_eq!(outcome.scripts, 2);
    assert_eq!(outcome.timers, 0);
    assert_eq!(outcome.text(), "changed\nwritten\nlast\n");
    assert_eq!(said(&outcome), ["before: 1", "after: 3 true"]);
    assert_eq!(outcome.status, Some(200));
    assert!(outcome.timings.interactive <= outcome.timings.load);
}

#[test]
fn an_external_script_holds_the_parser_up_until_it_has_run() {
    let pages = Pages::new();
    let server = pages.server(vec![
        (
            "/page",
            Route::html(
                r#"<body><p>before</p>
<script src="/late.js" onload="console.log('script loaded', document.readyState)"></script>
<script>console.log("after:", !!document.getElementById("made"), document.readyState);</script>
<p>after</p></body>"#,
            ),
        ),
        (
            "/late.js",
            Route::script(
                r#"console.log("external");
var p = document.createElement("p");
p.id = "made";
p.textContent = "made";
document.body.appendChild(p);"#,
            ),
        ),
    ]);
    let outcome = pages.load(&server.url("/page"), Options::default());
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    assert_eq!(
        said(&outcome),
        ["external", "script loaded loading", "after: true loading"]
    );
    assert_eq!(outcome.text(), "before\nmade\nafter\n");
    assert_eq!(outcome.scripts, 2);
}

#[test]
fn a_missing_external_script_is_reported_and_the_page_goes_on() {
    let pages = Pages::new();
    let server = pages.server(vec![(
        "/page",
        Route::html(
            r#"<body><script src="/gone.js" onerror="console.log('script failed')"></script>
<script>console.log("still running")</script></body>"#,
        ),
    )]);
    let outcome = pages.load(&server.url("/page"), Options::default());
    assert_eq!(outcome.state, LoadState::Loaded);
    assert_eq!(outcome.scripts, 1);
    // A browser refuses a script served as text, whatever its status.
    assert_eq!(
        said(&outcome),
        [
            "Failed to load resource: the server responded with a status of 404 (Not Found)"
                .to_owned(),
            format!(
                "refused to execute {}/gone.js: its MIME type (text/plain) is not executable",
                server.base()
            ),
            "script failed".to_owned(),
            "still running".to_owned(),
        ]
    );
}

#[test]
fn a_script_arriving_in_pieces_runs_once_whole() {
    let pages = Pages::new();
    let server = pages.server(vec![(
        "/slow",
        Route::Chunked {
            content_type: "text/html; charset=utf-8",
            chunks: vec![
                (
                    0,
                    b"<body><p>one</p><script>console.log('saw', document.querySelectorAll('p').length);".to_vec(),
                ),
                (40, b"document.write('<p>two</p>');</script>".to_vec()),
                (40, b"<p>three</p></body>".to_vec()),
            ],
        },
    )]);
    let outcome = pages.load(&server.url("/slow"), Options::default());
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    assert_eq!(said(&outcome), ["saw 1"]);
    assert_eq!(outcome.text(), "one\ntwo\nthree\n");
}

#[test]
fn deferred_and_inserted_scripts_run_before_the_load_event() {
    let pages = Pages::new();
    let server = pages.server(vec![
        (
            "/page",
            Route::html(
                r#"<head>
<script defer src="/deferred.js"></script>
<script>console.log("inline early")</script>
</head><body><p>content</p>
<script>
  var s = document.createElement("script");
  s.src = "/inserted.js";
  document.head.appendChild(s);
  document.addEventListener("DOMContentLoaded", () => console.log("domcontentloaded", document.readyState));
</script></body>"#,
            ),
        ),
        ("/deferred.js", Route::script(r#"console.log("deferred", document.querySelectorAll("p").length);"#)),
        ("/inserted.js", Route::script(r#"console.log("inserted")"#)),
    ]);
    let outcome = pages.load(&server.url("/page"), Options::default());
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    assert_eq!(
        said(&outcome),
        [
            "inline early",
            "inserted",
            "deferred 1",
            "domcontentloaded interactive",
        ]
    );
    assert_eq!(outcome.scripts, 4);
}

#[test]
fn a_late_script_sees_only_what_precedes_it_and_writes_where_it_is() {
    // One short document, all of it arriving at once: the parser still
    // stops at each `</script>`, so the last script finds the footer
    // unparsed, and what it writes comes before it.
    let pages = Pages::new();
    let server = pages.server(vec![(
        "/page",
        Route::html(
            r#"<body><p>one</p><script>console.log("first")</script>
<script>
  console.log("saw", document.querySelectorAll("p").length, !!document.querySelector("footer"));
  document.write("<p>late</p>");
</script>
<footer>footer</footer><p>after</p></body>"#,
        ),
    )]);
    let outcome = pages.load(&server.url("/page"), Options::default());
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    assert_eq!(said(&outcome), ["first", "saw 1 false"]);
    assert_eq!(outcome.text(), "one\nlate\nfooter\nafter\n");
}

#[test]
fn a_script_a_script_inserts_runs_once_the_parser_has_moved_on() {
    // As a browser does: the script is fetched while the parser goes on, so
    // it finds what comes after the script that inserted it.
    let pages = Pages::new();
    let server = pages.server(vec![
        (
            "/page",
            Route::html(
                r#"<body><script>
  var s = document.createElement("script");
  s.src = "/inserted.js";
  document.body.appendChild(s);
  console.log("inserted");
</script>
<div id="product"></div></body>"#,
            ),
        ),
        (
            "/inserted.js",
            Route::script(
                r#"console.log("running", document.readyState);
document.getElementById("product").textContent = "found";"#,
            ),
        ),
    ]);
    let outcome = pages.load(&server.url("/page"), Options::default());
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    assert_eq!(said(&outcome), ["inserted", "running loading"]);
    assert_eq!(outcome.text(), "found\n");
}

#[test]
fn an_inline_script_a_script_inserts_runs_at_once() {
    let pages = Pages::new();
    let server = pages.server(vec![(
        "/page",
        Route::html(
            r#"<body><script>
  var s = document.createElement("script");
  s.textContent = "console.log('from the inserted script', document.body.children.length)";
  document.body.appendChild(s);
  console.log("after inserting");
</script><p>later</p></body>"#,
        ),
    )]);
    let outcome = pages.load(&server.url("/page"), Options::default());
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    // Once the script that inserted it is done, and before the parser has
    // moved on: the paragraph after it is not there yet.
    assert_eq!(
        said(&outcome),
        ["after inserting", "from the inserted script 2"]
    );
}

#[test]
fn timers_due_at_load_run_and_a_settle_waits_for_the_rest() {
    let pages = Pages::new();
    let server = pages.server(vec![(
        "/page",
        Route::html(
            r#"<body><script>
  setTimeout(() => { console.log("tick"); document.body.dataset.tick = "tock"; }, 0);
  setTimeout(() => console.log("late"), 60);
  addEventListener("load", () => console.log("load"));
</script></body>"#,
        ),
    )]);

    let now = pages.load(&server.url("/page"), Options::default());
    assert_eq!(now.state, LoadState::Loaded);
    assert_eq!(said(&now), ["load", "tick"]);
    assert_eq!(now.timers, 1);
    assert!(now.html().contains("data-tick=\"tock\""), "{}", now.html());

    let options = Options {
        settle: Duration::from_millis(300),
        ..Options::default()
    };
    let later = pages.load(&server.url("/page"), options);
    assert_eq!(said(&later), ["load", "tick", "late"]);
    assert_eq!(later.timers, 2);
}

#[test]
fn an_untimed_page_does_not_wait_out_the_settle() {
    let pages = Pages::new();
    let server = pages.server(vec![(
        "/page",
        Route::html(r#"<body><p>quiet</p><script>console.log("only this")</script></body>"#),
    )]);
    let options = Options {
        settle: Duration::from_secs(30),
        ..Options::default()
    };
    let started = Instant::now();
    let outcome = pages.load(&server.url("/page"), options);
    assert_eq!(outcome.state, LoadState::Loaded);
    assert_eq!(outcome.timers, 0);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "waited for nothing"
    );
}

#[test]
fn timers_can_be_left_altogether() {
    let pages = Pages::new();
    let server = pages.server(vec![(
        "/page",
        Route::html(r#"<body><script>setTimeout(() => document.body.dataset.ran = "yes", 0);</script></body>"#),
    )]);
    let options = Options {
        timers: false,
        ..Options::default()
    };
    let outcome = pages.load(&server.url("/page"), options);
    assert_eq!(outcome.state, LoadState::Loaded);
    assert_eq!(outcome.timers, 0);
    assert!(!outcome.html().contains("data-ran"), "{}", outcome.html());
}

#[test]
fn a_runaway_script_is_cut_off_and_the_document_is_parsed_to_the_end() {
    let pages = Pages::new();
    let server = pages.server(vec![(
        "/page",
        Route::html(
            r#"<body><p>before</p>
<script>addEventListener("load", () => console.log("load ran")); console.log("starting"); for (;;) {}</script>
<p>after</p>
<script>console.log("never")</script></body>"#,
        ),
    )]);
    let options = Options::default().with_budget(quick(100));
    let started = Instant::now();
    let outcome = pages.load(&server.url("/page"), options);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the load took {:?}",
        started.elapsed()
    );
    assert_eq!(outcome.state, LoadState::ScriptLimit);
    assert_eq!(outcome.scripts, 1);
    // Nothing of the page ran after it: not the next script, not the load
    // event.
    assert_eq!(
        said(&outcome),
        [
            "starting",
            "Stopped: a script ran past the 100 ms a page may spend on one",
        ]
    );
    assert!(outcome.text().contains("after"), "{}", outcome.text());
    assert_eq!(outcome.state, LoadState::ScriptLimit);
}

#[test]
fn a_runaway_load_handler_is_cut_off() {
    let pages = Pages::new();
    let server = pages.server(vec![(
        "/page",
        Route::html(
            r#"<body><script>
  addEventListener("load", () => { console.log("in load"); for (;;) {} });
  console.log("set");
</script></body>"#,
        ),
    )]);
    let options = Options::default().with_budget(quick(100));
    let started = Instant::now();
    let outcome = pages.load(&server.url("/page"), options);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the load took {:?}",
        started.elapsed()
    );
    assert_eq!(outcome.state, LoadState::ScriptLimit);
    assert_eq!(
        said(&outcome),
        [
            "set",
            "in load",
            "Stopped: a script ran past the 100 ms a page may spend on one"
        ]
    );
    assert!(outcome.timings.load.is_some());
    assert!(outcome.timings.interactive <= outcome.timings.load);
}

#[test]
fn a_runaway_timer_callback_is_cut_off() {
    let pages = Pages::new();
    let server = pages.server(vec![(
        "/page",
        Route::html(r#"<body><script>setTimeout(() => { console.log("in timer"); for (;;) {} }, 0);</script></body>"#),
    )]);
    let options = Options::default().with_budget(quick(100));
    let started = Instant::now();
    let outcome = pages.load(&server.url("/page"), options);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the load took {:?}",
        started.elapsed()
    );
    assert_eq!(outcome.state, LoadState::ScriptLimit);
    assert_eq!(outcome.timers, 1);
    assert_eq!(
        said(&outcome),
        [
            "in timer",
            "Stopped: a script ran past the 100 ms a page may spend on one"
        ]
    );
}

#[test]
fn an_interval_is_run_no_more_times_than_the_budget_allows() {
    let pages = Pages::new();
    let server = pages.server(vec![(
        "/page",
        Route::html(
            r#"<body><script>
  var ticks = 0;
  setInterval(() => { ticks += 1; document.body.dataset.ticks = ticks; }, 0);
</script></body>"#,
        ),
    )]);
    let budget = Budget {
        max_timers: 6,
        ..Budget::default()
    };
    let options = Options {
        settle: Duration::from_secs(5),
        ..Options::default().with_budget(budget)
    };
    let started = Instant::now();
    let outcome = pages.load(&server.url("/page"), options);
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "the load took {:?}",
        started.elapsed()
    );
    assert_eq!(outcome.state, LoadState::Loaded);
    assert_eq!(outcome.timers, 6);
    assert!(
        outcome.html().contains("data-ticks=\"6\""),
        "{}",
        outcome.html()
    );
}

#[test]
fn too_many_scripts_stop_the_rest() {
    let pages = Pages::new();
    let server = pages.server(vec![(
        "/page",
        Route::html(
            r#"<body><script>console.log("one")</script><script>console.log("two")</script>
<script>console.log("three")</script><p>kept</p></body>"#,
        ),
    )]);
    let budget = Budget {
        max_scripts: 2,
        ..Budget::default()
    };
    let outcome = pages.load(&server.url("/page"), Options::default().with_budget(budget));
    assert_eq!(outcome.state, LoadState::ScriptLimit);
    assert_eq!(outcome.scripts, 2);
    assert_eq!(
        said(&outcome),
        ["one", "two", "Stopped: a page may run at most 2 scripts"]
    );
    assert!(outcome.text().contains("kept"));
    assert!(
        outcome
            .errors()
            .any(|entry| entry.text.contains("at most 2 scripts"))
    );
}

#[test]
fn scripts_can_be_switched_off() {
    let pages = Pages::new();
    let server = pages.server(vec![(
        "/page",
        Route::html(r#"<body><p>as written</p><script>document.querySelector("p").textContent = "changed";</script></body>"#),
    )]);
    let options = Options {
        scripts: false,
        ..Options::default()
    };
    let outcome = pages.load(&server.url("/page"), options);
    assert_eq!(outcome.state, LoadState::Loaded);
    assert_eq!(outcome.scripts, 0);
    assert!(outcome.console.is_empty(), "{:?}", outcome.console);
    assert_eq!(outcome.text(), "as written\n");
}

#[test]
fn a_document_too_large_is_cut_short_at_the_limit() {
    let pages = Pages::new();
    let line = "<p>0123456789012345678901234567890123456789</p>";
    let html = format!(
        "<body>{}{line}{line}{line}{line}{line}{line}{line}{line}</body>",
        line
    );
    assert!(html.len() > 380, "{}", html.len());
    let server = pages.server(vec![("/page", Route::html(&html))]);
    let budget = Budget {
        max_bytes: 200,
        ..Budget::default()
    };
    let outcome = pages.load(&server.url("/page"), Options::default().with_budget(budget));
    assert_eq!(outcome.state, LoadState::Truncated);
    assert_eq!(outcome.status, Some(200));
    assert!(
        outcome
            .error
            .as_deref()
            .is_some_and(|error| error.contains("200 bytes")),
        "{:?}",
        outcome.error
    );
    // What arrived was parsed, up to the limit: whole lines, then what of
    // the next one fit.
    let text = outcome.text();
    let mut lines = text.lines();
    let words = &line[3..43];
    for _ in 0..4 {
        assert_eq!(lines.next(), Some(words), "{text}");
    }
    let rest = lines.next().expect("the cut line");
    assert!(
        words.starts_with(rest) && rest.len() < words.len(),
        "{text}"
    );
    assert_eq!(lines.next(), None, "{text}");
    assert!(
        outcome
            .errors()
            .any(|entry| entry.text.contains("cut short"))
    );
}

#[test]
fn a_text_document_is_shown_as_its_text() {
    let pages = Pages::new();
    let server = pages.server(vec![
        (
            "/notes",
            Route::text(
                "text/plain; charset=utf-8",
                "first <b> line\nsecond & line\n",
            ),
        ),
        (
            "/data",
            Route::text("application/json", r#"{"a": 1, "b": [true, null]}"#),
        ),
    ]);
    let notes = pages.load(&server.url("/notes"), Options::default());
    assert_eq!(notes.state, LoadState::Loaded, "{:?}", notes.error);
    assert_eq!(notes.mime.as_deref(), Some("text/plain"));
    assert_eq!(notes.text(), "first <b> line\nsecond & line\n");
    let data = pages.load(&server.url("/data"), Options::default());
    assert_eq!(data.text(), "{\"a\": 1, \"b\": [true, null]}\n");
}

#[test]
fn a_document_with_no_type_says_what_it_is() {
    let pages = Pages::new();
    let server = pages.server(vec![
        (
            "/markup",
            Route::Untyped {
                body: b"<body><p>sniffed</p><script>console.log('ran')</script></body>".to_vec(),
            },
        ),
        (
            "/words",
            Route::Untyped {
                body: b"plain words, 3 < 4".to_vec(),
            },
        ),
    ]);
    let markup = pages.load(&server.url("/markup"), Options::default());
    assert_eq!(markup.mime, None);
    assert_eq!(markup.state, LoadState::Loaded, "{:?}", markup.error);
    assert_eq!(markup.text(), "sniffed\n");
    assert_eq!(said(&markup), ["ran"]);
    let words = pages.load(&server.url("/words"), Options::default());
    assert_eq!(words.state, LoadState::Loaded, "{:?}", words.error);
    assert_eq!(words.text(), "plain words, 3 < 4\n");
}

#[test]
fn redirects_are_followed_to_the_last_address() {
    let pages = Pages::new();
    let server = pages.server(vec![
        (
            "/start",
            Route::Redirect {
                location: "/hop".to_owned(),
                status: 301,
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
            "/page",
            Route::html(
                r#"<body><p>arrived</p><script>console.log(location.pathname)</script></body>"#,
            ),
        ),
    ]);
    let outcome = pages.load(&server.url("/start"), Options::default());
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    assert_eq!(outcome.url, server.url("/page"));
    assert_eq!(outcome.status, Some(200));
    assert_eq!(said(&outcome), ["/page"]);
    assert_eq!(outcome.text(), "arrived\n");
}

#[test]
fn an_error_status_is_still_a_document() {
    let pages = Pages::new();
    let server = pages.server(vec![("/gone", Route::status(404, "not here"))]);
    let outcome = pages.load(&server.url("/gone"), Options::default());
    assert_eq!(outcome.state, LoadState::Loaded);
    assert_eq!(outcome.status, Some(404));
    assert_eq!(outcome.text(), "not here\n");
    assert!(
        outcome
            .errors()
            .any(|entry| entry.text.contains("status of 404"))
    );
}

#[test]
fn a_refused_connection_fails_the_load() {
    let pages = Pages::new();
    // A port that was listening a moment ago, and is not any more.
    let address = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap()
    };
    let outcome = pages.load(&format!("http://{address}/page"), Options::default());
    assert_eq!(outcome.state, LoadState::Failed);
    assert_eq!(outcome.status, None);
    assert!(outcome.error.is_some(), "nothing said what went wrong");
    assert_eq!(outcome.scripts, 0);
    assert_eq!(outcome.text(), "");
}

#[test]
fn an_address_nobody_answers_times_out_within_the_budget() {
    let pages = Pages::new();
    let server = pages.server(vec![(
        "/hang",
        Route::Delay {
            milliseconds: 10_000,
        },
    )]);
    let budget = Budget {
        timeout: Duration::from_millis(300),
        ..Budget::default()
    };
    let started = Instant::now();
    let outcome = pages.load(&server.url("/hang"), Options::default().with_budget(budget));
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "the load took {:?}",
        started.elapsed()
    );
    assert_eq!(outcome.state, LoadState::Failed);
    assert!(
        outcome
            .error
            .as_deref()
            .is_some_and(|error| error.contains("timed out")),
        "{:?}",
        outcome.error
    );
}

#[test]
fn an_unsupported_address_fails_before_any_request() {
    let pages = Pages::new();
    let outcome = pages.load("file:///etc/hosts", Options::default());
    assert_eq!(outcome.state, LoadState::Failed);
    assert!(
        outcome
            .error
            .as_deref()
            .is_some_and(|error| error.contains("scheme")),
        "{:?}",
        outcome.error
    );
}

#[test]
fn the_identity_is_what_the_page_sees() {
    let pages = Pages::new();
    let server = pages.server(vec![(
        "/page",
        Route::html(r#"<body><script>console.log(navigator.userAgent, navigator.platform, navigator.language)</script></body>"#),
    )]);
    let identity =
        stint_net::Identity::emulated(stint_net::Browser::Chrome, stint_net::Platform::Windows)
            .with_user_agent("Stint/1.0 (+https://example.invalid)");
    let options = Options::default().with_identity(identity);
    let outcome = pages.load(&server.url("/page"), options);
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    assert_eq!(
        said(&outcome),
        ["Stint/1.0 (+https://example.invalid) Win32 en-US"]
    );
}

#[test]
fn sniffing_counts_the_first_chunk_against_the_limit() {
    let pages = Pages::new();
    let server = pages.server(vec![(
        "/",
        Route::Untyped {
            body: b"<p>ok</p><script>console.log('beyond')</script>".to_vec(),
        },
    )]);
    let outcome = pages.load(
        &server.url("/"),
        Options::default().with_budget(Budget {
            max_bytes: 9,
            ..Budget::default()
        }),
    );
    assert_eq!(outcome.state, LoadState::Truncated);
    assert_eq!(outcome.bytes, 9);
    assert_eq!(outcome.scripts, 0);
}

#[test]
fn unsuccessful_script_response_fires_error_without_evaluating() {
    let pages = Pages::new();
    let html = r#"<script src="/missing" onerror="console.log('error')" onload="console.log('loaded')"></script>"#;
    let server = pages.server(vec![
        ("/", Route::html(html)),
        (
            "/missing",
            Route::Body {
                content_type: "application/javascript",
                status: 404,
                body: b"console.log('ran')".to_vec(),
            },
        ),
    ]);
    let outcome = pages.load(&server.url("/"), Options::default());
    assert_eq!(outcome.scripts, 0);
    assert_eq!(said(&outcome).last(), Some(&"error"));
}

#[test]
fn promise_callbacks_share_the_script_budget() {
    let pages = Pages::new();
    let html = r#"<script>
        Promise.resolve().then(() => {
            const end = Date.now() + 500;
            while (Date.now() < end) {}
            console.log('over');
        });
    </script><script>console.log('late')</script><p>tail</p>"#;
    let server = pages.server(vec![("/", Route::html(html))]);
    let outcome = pages.load(&server.url("/"), Options::default().with_budget(quick(50)));
    assert_eq!(outcome.state, LoadState::ScriptLimit);
    assert_eq!(outcome.scripts, 1);
    assert!(!said(&outcome).contains(&"over"));
    assert_eq!(outcome.text(), "tail\n");
}

#[test]
fn checkpoints_separate_timers_and_events() {
    let pages = Pages::new();
    let server = pages.server(vec![(
        "/",
        Route::html(
            r#"<script>
 document.addEventListener('DOMContentLoaded',()=>Promise.resolve().then(()=>console.log('ready')));
 window.addEventListener('load',()=>console.log('load'));
 setTimeout(()=>{console.log('first');Promise.resolve().then(()=>console.log('promise'))},0);
 setTimeout(()=>console.log('second'),0);
 </script>"#,
        ),
    )]);
    let outcome = pages.load(&server.url("/"), Options::default());
    assert_eq!(
        said(&outcome),
        ["ready", "load", "first", "promise", "second"]
    );
}

#[test]
fn deferred_downloads_share_one_deadline() {
    let pages = Pages::new();
    let server = pages.server(vec![
        (
            "/",
            Route::html("<script defer src='/slow'></script><script defer src='/slow'></script>"),
        ),
        (
            "/slow",
            Route::Chunked {
                content_type: "application/javascript",
                chunks: vec![(350, b"console.log('done')".to_vec())],
            },
        ),
    ]);
    let start = Instant::now();
    let outcome = pages.load(
        &server.url("/"),
        Options::default().with_budget(Budget {
            timeout: Duration::from_millis(450),
            ..Budget::default()
        }),
    );
    assert!(start.elapsed() < Duration::from_millis(650));
    assert_eq!(outcome.state, LoadState::ScriptLimit);
    assert_eq!(outcome.scripts, 1);
}

#[test]
fn fetch_and_xhr_deliver_json_and_preserve_http_status() {
    let pages = Pages::new();
    let html = r#"<body><p></p><script>
      fetch('item.json?token=private').then(async r => {
        document.querySelector('p').textContent = (await r.json()).name;
        try { await r.text(); } catch (e) { console.log(e.name); }
      });
      const xhr = new XMLHttpRequest();
      xhr.open('GET','item.json');
      xhr.responseType = 'json';
      xhr.addEventListener('load', function() {console.log(this.status, this.response.name);});
      xhr.send();
      fetch('/missing').then(r => console.log(r.status,r.ok));
      fetch('https://other.invalid/').catch(e => console.log('blocked'));
    </script>"#;
    let server = pages.server(vec![
        ("/", Route::html(html)),
        (
            "/item.json",
            Route::text("application/json", r#"{"name":"tea"}"#),
        ),
    ]);
    let options = Options {
        trace_api: true,
        timers: false,
        ..Default::default()
    };
    let outcome = pages.load(&server.url("/"), options);
    assert_eq!(outcome.text(), "tea\n", "{:?}", said(&outcome));
    assert_eq!(outcome.api_calls.len(), 3);
    assert!(outcome.api_calls.iter().all(|r| !r.path.contains('?')));
    for message in ["TypeError", "200 tea", "404 false", "blocked"] {
        assert!(said(&outcome).contains(&message), "{:?}", said(&outcome));
    }
}

#[test]
fn a_page_adds_headers_to_its_requests_and_cannot_forge_the_browsers() {
    let pages = Pages::new();
    let html = r#"<script>
      const show = who => text => console.log(who, text.split('\n')
        .filter(line => /^(accept|x-.*|cookie|origin):/.test(line)).join(' '));
      const headers = {Accept: 'application/json', 'X-A': 'e', Cookie: 'a=b', Origin: 'https://evil.test'};
      fetch('/echo', {headers}).then(r => r.text()).then(show('fetch'));
      const xhr = new XMLHttpRequest();
      xhr.open('GET', '/echo');
      xhr.setRequestHeader('X-B', '1');
      xhr.setRequestHeader('X-B', '2');
      xhr.onload = () => { show('xhr')(xhr.responseText.replace(/^accept:.*\n/m, '')); console.log(xhr.getResponseHeader('Content-Type')); };
      xhr.send();
      fetch('/echo', {headers: {'X-C': 'a\r\nHost: b'}}).catch(e => console.log(e.message));
      const post = new XMLHttpRequest();
      post.open('POST', '/echo');
      post.onerror = () => console.log('post failed', post.status);
      post.send('x');
      console.log(new RangeError('seen'));
    </script>"#;
    let server = pages.server(vec![
        ("/", Route::html(html)),
        ("/echo", Route::EchoHeaders),
    ]);
    let outcome = pages.load(&server.url("/"), Options::default());
    let said = said(&outcome).join("|");
    for message in [
        "fetch accept:application/json x-a:e",
        "xhr x-b:1, 2|",
        "text/plain",
        "Invalid header value",
        "post failed 0",
        "RangeError: seen",
    ] {
        assert!(said.contains(message), "{message}: {said}");
    }
    assert!(
        !said.contains("cookie:") && !said.contains("evil"),
        "{said}"
    );
}

#[test]
fn storage_is_scoped_by_origin_and_tab() {
    let pages = Pages::new();
    let html = r#"<script>
      console.log(localStorage.getItem("k"), sessionStorage.k);
      localStorage.setItem("k",42);
      sessionStorage.k="tab";
      console.log(localStorage.key(0),localStorage.length,Object.keys(sessionStorage).join());
    </script>"#;
    let server = pages.server(vec![("/", Route::html(html))]);
    let other = pages.server(vec![("/", Route::html(html))]);
    let profile = stint_webapi::storage::Storage::default();
    let mut opts = Options {
        storage: Some(profile.clone()),
        ..Default::default()
    };
    assert_eq!(
        said(&pages.load(&server.url("/"), opts.clone())),
        ["null undefined", "k 1 k"]
    );
    assert_eq!(
        said(&pages.load(&server.url("/"), opts.clone()))[0],
        "42 tab"
    );
    assert_eq!(
        said(&pages.load(&other.url("/"), opts.clone()))[0],
        "null undefined"
    );
    opts.storage = Some(profile.new_tab());
    assert_eq!(said(&pages.load(&server.url("/"), opts))[0], "42 undefined");
}

#[test]
fn fragment_observation_and_iteration_work_together() {
    let pages = Pages::new();
    let html = r#"<body><script>
      const params = new URLSearchParams('?a=hello+world&a=2');
      console.log(params.getAll('a').join());
      document.body.insertAdjacentHTML('beforeend','<noscript>fallback</noscript><table></table>');
      document.querySelector('table').innerHTML='<tr><td>tea</td></tr>';
      const mo=new MutationObserver(records=>console.log(records.map(r=>r.type).join()));
      mo.observe(document.body,{attributes:true,childList:true,subtree:true});
      document.body.setAttribute('data-ok','yes');
      document.body.appendChild(document.createElement('div'));
      const walker=document.createTreeWalker(document.querySelector('table'),NodeFilter.SHOW_ELEMENT);
      console.log(walker.nextNode().localName);
      const io=new IntersectionObserver(entries=>{console.log(entries.length);io.disconnect()});
      io.observe(document.body);
      const style=document.createElement('style');
      document.head.appendChild(style);
      const sheet=document.styleSheets[0];
      sheet.insertRule('div {color: red}');
      console.log(sheet.cssRules.length);
    </script>"#;
    let server = pages.server(vec![("/", Route::html(html))]);
    let outcome = pages.load(
        &server.url("/"),
        Options {
            settle: Duration::from_millis(200),
            ..Default::default()
        },
    );
    assert!(outcome.html().contains("<noscript>fallback</noscript>"));
    assert_eq!(
        said(&outcome),
        ["hello world,2", "tbody", "1", "attributes,childList", "1"]
    );
}

#[test]
fn downloads_are_bounded_and_redirects_do_not_escape_the_origin() {
    let pages = Pages::new();
    let other = pages.server(vec![("/", Route::text("text/plain", "external"))]);
    let html = r#"<script>
      fetch('/big').catch(()=>console.log('too large'));
      fetch('/redirect').catch(()=>console.log('blocked'));
    </script>"#;
    let server = pages.server(vec![
        ("/", Route::html(html)),
        ("/big", Route::text("text/plain", &"x".repeat(1024))),
        (
            "/redirect",
            Route::Redirect {
                location: other.url("/"),
                status: 302,
            },
        ),
    ]);
    let out = pages.load(
        &server.url("/"),
        Options::default().with_budget(Budget {
            max_bytes: 512,
            ..Default::default()
        }),
    );
    assert!(out.api_calls.is_empty());
    assert!(said(&out).contains(&"too large"));
    assert!(said(&out).contains(&"blocked"));
}

#[test]
fn box_padding_resolves_against_the_containing_width() {
    let pages = Pages::new();
    let html = r#"<style>.frame {width:320px} .frame > div { height:0; padding-bottom:56.25% }</style>
    <div class="frame"><div></div></div><script>
    const box = document.querySelector('.frame'), item = box.firstChild;
    console.log(box.offsetWidth,item.offsetHeight);
    box.style.width='160px';
    console.log(item.offsetHeight);
    box.remove();
    console.log(item.offsetHeight);
    </script>"#;
    let server = pages.server(vec![("/", Route::html(html))]);
    let out = pages.load(&server.url("/"), Options::default());
    assert_eq!(said(&out), ["320 180", "90", "0"]);
}

#[test]
fn module_graph_is_deferred_cached_and_supports_cycles_and_dynamic_import() {
    let pages = Pages::new();
    let server=pages.server(vec![
        ("/",Route::html(r#"<script nomodule>console.log('old')</script>
        <script type="module" src="/lib/main.js"></script>
        <script type="module">import {n} from './lib/a.js'; console.log('inline',n,document.currentScript===null)</script>
        <script>console.log('classic')</script><p>ready</p>"#)),
        ("/lib/main.js",Route::script("import {n} from './a.js'; console.log(document.querySelector('p').textContent,n,import.meta.url.endsWith('/lib/main.js')); const m=await import('./lazy.js'); console.log('lazy',m.default)")),
        ("/lib/a.js",Route::script("import {b} from './b.js'; console.log('once'); export const n=b()+1")),
        ("/lib/b.js",Route::script("import './a.js'; export function b(){return 41}")),
        ("/lib/lazy.js",Route::script("export default await Promise.resolve(3)"))
    ]);
    let out = pages.load(&server.url("/"), Options::default());
    assert_eq!(
        said(&out),
        [
            "classic",
            "once",
            "ready 42 true",
            "inline 42 true",
            "lazy 3"
        ]
    );
}
#[test]
fn module_rejects_non_js_and_bare_specifiers() {
    let pages = Pages::new();
    let server = pages.server(vec![
        (
            "/",
            Route::html(
                r#"<script type="module">import './a.js'; console.log('bad')</script>
        <script>import('pkg').catch(()=>console.log('rejected'))</script>"#,
            ),
        ),
        ("/a.js", Route::html("console.log('bad')")),
    ]);
    let out = pages.load(&server.url("/"), Options::default());
    assert!(said(&out).iter().any(|s| s.contains("MIME")));
    assert!(said(&out).contains(&"rejected"));
    assert!(!said(&out).contains(&"bad"));
}

#[test]
fn module_import_maps_apply_to_static_and_dynamic_specifiers() {
    let pages = Pages::new();
    let server=pages.server(vec![
        ("/",Route::html(r#"<script type="importmap">{"imports":{"answer":"./lib/main.js","lib/":"./lib/"}}</script>
          <script type="module">import n from 'answer'; console.log(document.readyState,n); import('lib/main.js').then(m=>console.log(m.default))</script>"#)),
        ("/lib/main.js",Route::script("console.log('once'); export default 42;"))
    ]);
    let out = pages.load(&server.url("/"), Options::default());
    assert_eq!(said(&out), ["once", "interactive 42", "42"]);
}

#[test]
fn modules_obey_budget_and_reject_cross_origin_or_failed_dynamic_imports() {
    let pages = Pages::new();
    let other = pages.server(vec![(
        "/external.js",
        Route::script("console.log('unexpected')"),
    )]);
    let page = format!(
        r#"<script type="module">import "{}";</script>
        <script>import('./bad.js').catch(()=>console.log('rejected'))</script>"#,
        other.url("/external.js")
    );
    let server = pages.server(vec![
        ("/", Route::html(&page)),
        ("/bad.js", Route::script("import {{broken;")),
        (
            "/graph",
            Route::html("<script type=module>import './a.js'</script>"),
        ),
        ("/a.js", Route::script("console.log('unexpected')")),
    ]);
    let out = pages.load(&server.url("/"), Options::default());
    assert!(said(&out).iter().any(|s| s.contains("CORS blocked module")));
    assert!(said(&out).contains(&"rejected"));
    assert!(!said(&out).contains(&"unexpected"));
    let capped = pages.load(
        &server.url("/graph"),
        Options::default().with_budget(Budget {
            max_scripts: 1,
            ..Default::default()
        }),
    );
    assert_eq!(capped.state, LoadState::ScriptLimit);
}

#[test]
fn anonymous_cors_modules_check_each_response_and_keep_secrets_local() {
    use std::io::{Read, Write};
    let pages = Pages::new();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let cdn = format!("http://{}", listener.local_addr().unwrap());
    let doc = format!(
        r#"<script type=module src="{cdn}/main.js"></script>
    <script>import('{cdn}/denied.js').catch(()=>console.log('denied'))</script>"#
    );
    let server = pages.server(vec![("/", Route::html(&doc))]);
    let origin = server.url("/").trim_end_matches('/').to_string();
    let worker = std::thread::spawn(move || {
        for stream in listener.incoming().take(3) {
            let mut connection = stream.unwrap();
            connection
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut data = vec![];
            let mut buf = [0; 1024];
            while !data.windows(4).any(|b| b == b"\r\n\r\n") {
                let n = connection.read(&mut buf).unwrap();
                assert_ne!(n, 0);
                data.extend_from_slice(&buf[..n]);
            }
            let request = String::from_utf8(data).unwrap().to_lowercase();
            assert!(request.contains(&format!("origin: {origin}")));
            assert!(!request.contains("secret"));
            let (allowed, body) = if request.contains("/main.js") {
                ("*", "import {n} from './child.js'; console.log(n)")
            } else if request.contains("/child.js") {
                (origin.as_str(), "export const n=42")
            } else {
                ("https://wrong.example", "console.log('unexpected')")
            };
            write!(connection,"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: text/javascript\r\nAccess-Control-Allow-Origin: {allowed}\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
        }
    });
    let mut options = Options::default();
    options
        .identity
        .extra_headers
        .push(("Authorization".into(), "secret".into()));
    options
        .identity
        .extra_headers
        .push(("Cookie".into(), "secret".into()));
    let result = pages.load(&server.url("/"), options);
    assert!(said(&result).contains(&"42"), "{:?}", said(&result));
    assert!(said(&result).contains(&"denied"));
    assert!(!said(&result).contains(&"unexpected"));
    worker.join().unwrap();
}

#[test]
fn small_static_optimization_does_not_skip_mixed_case_scripts() {
    let pages = Pages::new();
    let server = pages.server(vec![(
        "/",
        Route::html(
            "<p>before</p><ScRiPt>document.querySelector('p').textContent='after'</sCRipt>",
        ),
    )]);
    let result = pages.load(&server.url("/"), Options::default());
    assert_eq!(result.text().trim(), "after");
    assert_eq!(result.scripts, 1);
}

#[test]
fn batch_keeps_cookies_but_starts_a_fresh_document() {
    let pages = Pages::new();
    let site = pages.server(vec![
        (
            "/set",
            Route::SetCookie {
                cookie: "batch=yes; Path=/".into(),
            },
        ),
        ("/echo", Route::EchoHeaders),
    ]);
    let options = Options::default();
    let batch = stint_core::loader::Batch::new(pages.runtime.handle(), &options);
    batch.load(&site.url("/set"));
    assert!(batch.load(&site.url("/echo")).text().contains("batch=yes"));
    assert!(
        !pages
            .load(&site.url("/echo"), options)
            .text()
            .contains("batch=yes")
    );
}
