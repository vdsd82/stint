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
    // Before the call that inserted it returns, and before the parser has
    // moved on: the paragraph after it is not there yet.
    assert_eq!(
        said(&outcome),
        ["from the inserted script 2", "after inserting"]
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
fn timers_still_pending_at_the_end_are_counted() {
    let pages = Pages::new();
    let server = pages.server(vec![(
        "/page",
        Route::html(r#"<body><p>loading</p><script>setTimeout(() => document.body.dataset.done = "yes", 30000);</script></body>"#),
    )]);

    let outcome = pages.load(&server.url("/page"), Options::default());
    assert_eq!(outcome.state, LoadState::Loaded);
    assert_eq!(outcome.error, None);
    assert_eq!(outcome.timers, 0);
    assert_eq!(outcome.pending_timers, 1);
}

#[test]
fn a_timeout_that_ends_the_settle_wait_is_marked() {
    let pages = Pages::new();
    let server = pages.server(vec![(
        "/page",
        Route::html(r#"<body><p>loading</p><script>setTimeout(() => document.body.dataset.done = "yes", 30000);</script></body>"#),
    )]);
    let options = Options {
        settle: Duration::from_secs(10),
        ..Options::default().with_budget(Budget {
            timeout: Duration::from_millis(800),
            ..Budget::default()
        })
    };

    let started = Instant::now();
    let outcome = pages.load(&server.url("/page"), options);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "waited past the timeout"
    );
    assert_eq!(outcome.state, LoadState::Truncated);
    assert_eq!(outcome.pending_timers, 1);
    let error = outcome
        .error
        .as_deref()
        .expect("the cut to the wait is said");
    assert!(error.contains("1 timer still pending"), "{error}");
    assert!(!outcome.html().contains("data-done"));
}

#[test]
fn text_leaves_out_what_the_page_styles_hide() {
    let pages = Pages::new();
    let server = pages.server(vec![(
        "/page",
        Route::html(
            r#"<html><head><style>
  .gone { display: none }
  @media (min-width: 900px) { .wide-only { display: none } }
  .veiled { visibility: hidden }
  .veiled .shown { visibility: visible }
</style></head><body>
  <p class="gone">stylesheet hidden</p>
  <p class="wide-only">media hidden</p>
  <p class="veiled">veiled <span class="shown">inner shown</span></p>
  <p style="display: none">inline hidden</p>
  <p>visible</p>
</body></html>"#,
        ),
    )]);

    let outcome = pages.load(&server.url("/page"), Options::default());
    assert_eq!(outcome.state, LoadState::Loaded);
    assert_eq!(outcome.text(), "inner shown\nvisible\n");

    let narrow = Options {
        viewport: Some((600, 800)),
        ..Options::default()
    };
    let outcome = pages.load(&server.url("/page"), narrow);
    assert_eq!(outcome.text(), "media hidden\ninner shown\nvisible\n");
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
      post.onload = () => console.log('post', post.status);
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
        "post 200",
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

#[test]
fn script_redirects_recheck_cors_preserve_307_and_support_sync_xhr() {
    let pages = Pages::new();
    let remote = pages.server(vec![
        (
            "/ok",
            Route::With {
                content_type: "text/plain",
                body: b"foreign".to_vec(),
                headers: vec![("Access-Control-Allow-Origin", "*".into())],
            },
        ),
        (
            "/unchecked",
            Route::Redirect {
                status: 302,
                location: "/ok".into(),
            },
        ),
    ]);
    let html = r#"<script>
      const x=new XMLHttpRequest();
      x.open('POST','/post',false); x.send('payload');
      console.log('sync',x.status,x.readyState,x.responseURL.endsWith('/echo'),x.responseText.startsWith('POST /echo'),x.responseText.endsWith('payload'));
      fetch('/go',{method:'POST',body:'drop'}).then(async r=>console.log('follow',r.redirected,r.url.endsWith('/echo'),(await r.text()).startsWith('GET /echo')));
      fetch('/go',{redirect:'manual'}).then(r=>console.log('manual',r.status,r.type));
      fetch('/go',{redirect:'error'}).catch(()=>console.log('refused'));
      fetch('/remote').then(async r=>console.log(r.type,await r.text()));
      fetch('/remote',{mode:'same-origin'}).catch(()=>console.log('local only'));
      fetch('/unchecked').catch(()=>console.log('blocked intermediate'));
    </script>"#;
    let server = pages.server(vec![
        ("/", Route::html(html)),
        ("/echo", Route::EchoRequest),
        (
            "/go",
            Route::Redirect {
                status: 302,
                location: "/echo".into(),
            },
        ),
        (
            "/post",
            Route::Redirect {
                status: 307,
                location: "/echo".into(),
            },
        ),
        (
            "/remote",
            Route::Redirect {
                status: 302,
                location: remote.url("/ok"),
            },
        ),
        (
            "/unchecked",
            Route::Redirect {
                status: 302,
                location: remote.url("/unchecked"),
            },
        ),
    ]);
    let out = pages.load(&server.url("/"), Options::default());
    let lines = said(&out);
    for expected in [
        "sync 200 4 true true true",
        "follow true true true",
        "manual 0 opaqueredirect",
        "refused",
        "cors foreign",
        "local only",
        "blocked intermediate",
    ] {
        assert!(
            lines.contains(&expected),
            "{expected} missing from {lines:?}"
        );
    }
}

#[test]
fn scripts_can_observe_the_first_binary_chunk_before_the_server_finishes() {
    use std::io::{Read, Write};
    let pages = Pages::new();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let html = r#"<script>
      fetch('/data').then(async response=>{
        const copy=response.clone(), reader=response.body.getReader();
        const first=await reader.read();
        if(first.value[0]===255) await fetch('/ack');
        const rest=await reader.read();
        console.log(first.value[0],rest.value[0],(await reader.read()).done,(await copy.bytes()).join());
      });
    </script>"#;
    std::thread::spawn(move || {
        let next = || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut data = Vec::new();
            while !data.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                socket.read_exact(&mut byte).unwrap();
                data.push(byte[0]);
            }
            socket
        };
        write!(next(),"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",html.len(),html).unwrap();
        let mut data = next();
        data.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n\xff")
            .unwrap();
        write!(
            next(),
            "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        data.write_all(&[0]).unwrap();
    });
    let out = pages.load(
        &url,
        Options::default().with_budget(Budget {
            timeout: Duration::from_secs(4),
            ..Default::default()
        }),
    );
    assert_eq!(said(&out), ["255 0 true 255,0"]);
}

#[test]
fn websocket_round_trip_on_the_page_origin() {
    use std::io::{Read, Write};
    let pages = Pages::new();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let html = r#"<script>
      const ws=new WebSocket('/echo');
      ws.onopen=()=>ws.send('hello');
      ws.onmessage=e=>{console.log(e.data);ws.close(1000,'done');};
      ws.onclose=e=>console.log(e.code,e.reason,e.wasClean);
    </script>"#;
    std::thread::spawn(move || {
        let (mut http, _) = listener.accept().unwrap();
        let mut buf = [0; 4096];
        assert!(http.read(&mut buf).unwrap() > 0);
        write!(http,"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",html.len(),html).unwrap();
        drop(http);
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut ws = tungstenite::accept(stream).unwrap();
        let message = ws.read().unwrap();
        ws.send(message).unwrap();
        assert!(ws.read().unwrap().is_close());
        let _ = ws.flush();
    });
    let out = pages.load(
        &url,
        Options {
            settle: Duration::from_secs(2),
            ..Options::default()
        },
    );
    assert_eq!(said(&out), ["hello", "1000 done true"]);
}

#[test]
fn window_capabilities_do_work_and_database_writes_roll_back() {
    let pages = Pages::new();
    let html = r#"<script>
      const canvas=document.createElement('canvas');canvas.width=2;canvas.height=2;
      const ctx=canvas.getContext('2d');ctx.fillStyle='red';ctx.fillRect(0,0,1,1);
      console.log(ctx.getImageData(0,0,2,1).data.join(),canvas.toDataURL().startsWith('data:image/png;base64,iVBOR'));
      crypto.subtle.digest('SHA-256',new TextEncoder().encode('abc')).then(data=>console.log(new Uint8Array(data).slice(0,4).join()));
      const po=new PerformanceObserver(list=>console.log(list.getEntries()[0].name));
      po.observe({type:'mark'});performance.mark('ready');
      const face=new FontFace('Demo','local(Demo)');document.fonts.add(face);
      document.fonts.load('12px Demo').then(()=>console.log('font',document.fonts.check('12px Demo')));
      const anim=canvas.animate([{opacity:0},{opacity:1}],{duration:500,fill:'forwards'});
      anim.finish();anim.finished.then(()=>console.log(anim.playState,canvas.style.opacity));
      console.log('viewport',matchMedia('screen and (min-width: 1px)').matches,matchMedia('print').matches);
      const open=indexedDB.open('items',2);
      open.onupgradeneeded=()=>{
        const store=open.result.createObjectStore('tea',{keyPath:'id',autoIncrement:true});
        store.createIndex('label','name',{unique:true});
        store.add({name:'green'});
      };
      open.onsuccess=()=>{
        const db=open.result,tx=db.transaction('tea','readwrite');
        const request=tx.objectStore('tea').put({name:'other',id:1});
        request.onsuccess=()=>tx.abort();
        tx.onabort=()=>{
          const read=db.transaction('tea').objectStore('tea').index('label').get('green');
          read.onsuccess=()=>console.log('saved',read.result.id,read.result.name);
        };
      };
    </script>"#;
    let server = pages.server(vec![("/", Route::html(html))]);
    let out = pages.load(&server.url("/"), Options::default());
    let lines = said(&out);
    for line in [
        "255,0,0,255,0,0,0,0 true",
        "186,120,22,191",
        "ready",
        "font true",
        "finished 1",
        "viewport true false",
        "saved 1 green",
    ] {
        assert!(lines.contains(&line), "{line} missing from {lines:?}");
    }
}

#[test]
fn cross_origin_websocket_sends_page_origin_and_binary_frames() {
    let pages = Pages::new();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let html = format!(
        r#"<script>
      const ws=new WebSocket('ws://{}/echo');
      ws.binaryType='arraybuffer';
      ws.onopen=()=>ws.send(new Uint8Array([0,128,255]));
      ws.onmessage=e=>{{console.log(new Uint8Array(e.data).join());ws.close();}};
    </script>"#,
        listener.local_addr().unwrap()
    );
    let server = pages.server(vec![("/", Route::html(&html))]);
    let origin = server.url("/").trim_end_matches('/').to_string();
    std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        #[allow(clippy::result_large_err)]
        let verify = move |request: &tungstenite::handshake::server::Request, response| {
            assert_eq!(request.headers()["origin"], origin);
            Ok(response)
        };
        let mut socket = tungstenite::accept_hdr(stream, verify).unwrap();
        let message = socket.read().unwrap();
        assert!(message.is_binary());
        socket.send(message).unwrap();
        let _ = socket.read();
        let _ = socket.flush();
    });
    let out = pages.load(
        &server.url("/"),
        Options {
            settle: Duration::from_secs(2),
            ..Options::default()
        },
    );
    assert_eq!(said(&out), ["0,128,255"]);
}

#[test]
fn native_canvas_paths_animations_and_webcrypto() {
    let pages = Pages::new();
    let server=pages.server(vec![("/",Route::html(r#"<body><canvas width=100 height=50></canvas>
    <script>
    const canvas=document.querySelector('canvas'),ctx=canvas.getContext('2d');
    ctx.save();ctx.translate(10,10);ctx.fillStyle='red';ctx.beginPath();ctx.arc(0,0,8,0,Math.PI*2);ctx.fill();ctx.restore();
    console.log(ctx.getImageData(10,10,1,1).data.join());
    const gradient=ctx.createLinearGradient(0,0,100,0);
    gradient.addColorStop(0,'red');gradient.addColorStop(1,'blue');
    ctx.fillStyle=gradient;ctx.fillRect(0,20,100,10);
    console.log('gradient',ctx.getImageData(1,21,1,1).data[0]>230,ctx.getImageData(98,21,1,1).data[2]>230);
    ctx.fillStyle='black';ctx.fillText('Test',0,45);
    console.log('text',ctx.measureText('Test').width>0,ctx.getImageData(0,32,50,18).data.some(Boolean));
    const a=canvas.animate({opacity:[0,1],width:['10px','90px']},{duration:1000,fill:'both'});
    a.pause();a.currentTime=250;console.log('frame',canvas.style.opacity,canvas.style.width);
    a.finish();console.log('end',canvas.style.width);
    (async()=>{
      const subtle=crypto.subtle, bytes=new Uint8Array([42,73,15]);
      const key=await subtle.generateKey({name:'AES-GCM',length:256},false,['encrypt','decrypt']);
      const options={name:'AES-GCM',iv:crypto.getRandomValues(new Uint8Array(12))};
      const encrypted=await subtle.encrypt(options,key,bytes);
      console.log('aes',new Uint8Array(await subtle.decrypt(options,key,encrypted)).join());
      try {await subtle.exportKey('raw',key);}catch(e){console.log(e.name);}
      const mac=await subtle.importKey('raw',bytes,{name:'HMAC',hash:'SHA-256'},true,['sign','verify']);
      const signature=await subtle.sign('HMAC',mac,bytes);
      console.log('hmac',await subtle.verify('HMAC',mac,signature,bytes),await subtle.verify('HMAC',mac,signature,new Uint8Array()));
    })().catch(e=>console.log(e.message));
    </script>"#))]);
    let out = pages.load(&server.url("/"), Options::default());
    let lines = said(&out);
    for expected in [
        "255,0,0,255",
        "gradient true true",
        "text true true",
        "frame 0.25 30px",
        "end 90px",
        "aes 42,73,15",
        "InvalidAccessError",
        "hmac true false",
    ] {
        assert!(
            lines.contains(&expected),
            "{expected} missing from {lines:?}"
        );
    }
}

#[test]
fn a_clone_of_a_long_response_is_read_to_its_end() {
    let pages = Pages::new();
    let long = "0123456789".repeat(100_000);
    let server = pages.server(vec![
        (
            "/",
            Route::html(
                "<script>(async () => {
  const size = async response => (await response.arrayBuffer()).byteLength;
  const first = await fetch('/long');
  console.log(await size(first.clone()), await size(first));
  const second = await fetch('/long');
  second.clone();
  console.log(await size(second));
  const third = await fetch('/long');
  console.log(...await Promise.all([third.clone(), third.clone(), third].map(size)));
})();</script>",
            ),
        ),
        ("/long", Route::text("text/plain", &long)),
    ]);
    let outcome = pages.load(
        &server.url("/"),
        Options {
            settle: Duration::from_secs(5),
            ..Options::default()
        },
    );
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    assert_eq!(
        said(&outcome),
        ["1000000 1000000", "1000000", "1000000 1000000 1000000"]
    );
}

#[test]
fn a_loaded_page_that_is_written_anew_loads_again() {
    // `setContent` of the browser automation tools is made of this. The
    // answers are Chromium's.
    let pages = Pages::new();
    let server = pages.server(vec![
        (
            "/page",
            Route::html(
                r##"<p id=old>old</p><script>
setTimeout(() => {
  const old = document.querySelector("#old");
  addEventListener("load", () => console.log("load", document.readyState));
  console.log(document.open() === document, document.documentElement, document.readyState);
  document.write("<title>new</title><p>one</p><script>document.write('<i>in</i>');" +
    "console.log(document.querySelectorAll('i,u').length)</scr" + "ipt><u>after</u>");
  console.log(document.querySelector("p").textContent, old.isConnected, document.title);
  document.write("<script src=/late.js></scr" + "ipt><b>two</b>");
  document.close();
}, 0);
</script>"##,
            ),
        ),
        (
            "/late.js",
            Route::script("console.log('late', document.readyState)"),
        ),
        // One that comes from a file cannot take the page's place.
        (
            "/kept",
            Route::html("<p>kept</p><script defer src=/writes.js></script>"),
        ),
        ("/writes.js", Route::script("document.write('<p>lost</p>')")),
    ]);
    let outcome = pages.load(&server.url("/page"), Options::default());
    assert_eq!(outcome.text(), "one\ninaftertwo\n");
    assert_eq!(
        said(&outcome),
        [
            "true null loading",
            "1",
            "one false new",
            "late loading",
            "load complete"
        ]
    );
    let outcome = pages.load(&server.url("/kept"), Options::default());
    assert_eq!(outcome.text(), "kept\n");
}

#[test]
fn a_page_is_left_for_the_one_its_scripts_or_its_refresh_name() {
    let pages = Pages::new();
    let to = |script: &str| Route::html(&format!("<p>one</p><script>{script}</script><p>rest"));
    let refresh = |content: &str| {
        Route::html(&format!(
            "<meta http-equiv=Refresh content=\"{content}\"><p>one"
        ))
    };
    let ask = "<p>end</p><script>console.log(location.pathname + location.search, document.referrer.split('/').pop())</script>";
    let server = pages.server(vec![
        ("/end", Route::html(ask)),
        ("/href", to("location.href = '/end'; console.log('lost')")),
        ("/assign", to("location.assign('end')")),
        ("/replace", to("location.replace('/end')")),
        ("/window", to("window.location = '/end'")),
        ("/document", to("document.location = '/end'")),
        ("/part", to("location.pathname = '/end'")),
        ("/last", to("location = '/no'; location = '/end'")),
        ("/loaded", to("onload = () => location = '/end'")),
        ("/late", to("setTimeout(() => location = '/end', 20)")),
        ("/meta", refresh("0; url=/end")),
        (
            "/search",
            to("if (!location.search) location.search = 'a=1'"),
        ),
        (
            "/again",
            to("if (!document.cookie) { document.cookie = 'been=1'; location.reload(); }"),
        ),
        ("/slow", refresh("30;url=/end")),
        ("/itself", refresh("0")),
        (
            "/hash",
            to("location = '#there'; console.log(location.hash)"),
        ),
        ("/loop", to("location.reload()")),
        ("/file", to("location = 'file:///etc/hosts'")),
        (
            "/bad",
            to("try { location = 'http://[' } catch (e) { console.log(e.name) }"),
        ),
    ]);
    let load = |path: &str| {
        let options = Options {
            settle: Duration::from_millis(200),
            ..Options::default()
        };
        pages.load(&server.url(path), options)
    };
    for path in [
        "/href",
        "/assign",
        "/replace",
        "/window",
        "/document",
        "/part",
        "/last",
        "/loaded",
        "/late",
        "/meta",
    ] {
        let outcome = load(path);
        assert_eq!(outcome.text(), "end\n", "{path}");
        assert_eq!(outcome.url, server.url("/end"), "{path}");
        assert_eq!(said(&outcome), [format!("/end {}", &path[1..])], "{path}");
    }
    assert_eq!(load("/search").url, server.url("/search?a=1"));
    for path in ["/again", "/slow", "/itself"] {
        let outcome = load(path);
        assert_eq!(outcome.url, server.url(path));
        assert!(outcome.text().starts_with("one"), "{path}");
        assert!(said(&outcome).is_empty(), "{path}: {:?}", said(&outcome));
    }
    assert_eq!(said(&load("/hash")), ["#there"]);
    assert_eq!(said(&load("/bad")), ["SyntaxError"]);
    // What a page may not have, and a page that never ends, are said.
    let kept = load("/file");
    assert_eq!(kept.text(), "one\nrest\n");
    assert!(said(&kept)[0].starts_with("Not going to file:"));
    let outcome = load("/loop");
    assert_eq!(outcome.state, LoadState::Loaded);
    assert!(said(&outcome)[0].starts_with("Not followed:"));
}

#[test]
fn a_page_is_as_wide_as_its_window() {
    let pages = Pages::new();
    let html = r#"<div id=track style="width: 400px; height: 120px"><div id=items><p>x</p></div></div><script>
    const root = document.documentElement, body = document.body;
    console.log(root.clientWidth, root.clientHeight, root.scrollWidth, root.scrollHeight);
    console.log(body.clientWidth, body.offsetWidth, body.scrollWidth);
    console.log(root.getBoundingClientRect().width, body.getBoundingClientRect().width);
    // What fills a box until it is full comes to an end, as neither has a size.
    let n = 0;
    while (items.scrollHeight < 2 * track.clientHeight && n < 50) { items.append('more'); n++; }
    while (items.scrollWidth < 2 * track.clientWidth && n < 50) { items.append('more'); n++; }
    console.log(n, track.offsetWidth);
    body.style.width = '600px';
    console.log(body.clientWidth, root.clientWidth);
    </script>"#;
    let server = pages.server(vec![("/", Route::html(html))]);
    let out = pages.load(&server.url("/"), Options::default());
    assert_eq!(
        said(&out),
        [
            "1280 720 1280 720",
            "1280 1280 1280",
            "1280 1280",
            "0 400",
            "600 1280"
        ]
    );
}

#[test]
fn a_form_that_submits_itself_is_followed() {
    let pages = Pages::new();
    let form = |how: &str, submit: &str| {
        Route::html(&format!(
            "<form {how}><input name=a value='1 &amp;'><input type=checkbox name=b></form>{submit}"
        ))
    };
    let submit = "<script>document.forms[0].submit()</script>";
    let server = pages.server(vec![
        ("/get", form("action=/echo", submit)),
        ("/post", form("method=post action=/echo", submit)),
        (
            "/parts",
            form("method=post enctype=multipart/form-data action=/echo", submit),
        ),
        (
            "/asked",
            form(
                "action=/echo",
                "<script>document.forms[0].requestSubmit()</script>",
            ),
        ),
        (
            "/onload",
            Route::html(
                "<body onload='document.forms[0].submit()'><form action=/echo><input name=a value='1 &amp;'></form>",
            ),
        ),
        (
            "/kept",
            form(
                "action=/echo onsubmit='return false'",
                "<p>here</p><script>document.forms[0].requestSubmit()</script>",
            ),
        ),
        (
            "/window",
            form("action=/echo target=_blank", &format!("<p>here</p>{submit}")),
        ),
        ("/echo", Route::EchoRequest),
    ]);
    let load = |path: &str| pages.load(&server.url(path), Options::default());
    for path in ["/get", "/asked", "/onload"] {
        let out = load(path);
        assert_eq!(out.url, server.url("/echo?a=1+%26"), "{path}");
        assert!(out.text().contains("GET /echo"), "{path}: {}", out.text());
    }
    let post = load("/post").text();
    assert!(post.contains("POST /echo"), "{post}");
    assert!(
        post.contains("content-type:application/x-www-form-urlencoded") && post.contains("a=1+%26"),
        "{post}"
    );
    let parts = load("/parts").text();
    assert!(
        parts.contains("content-type:multipart/form-data; boundary=----StintForm"),
        "{parts}"
    );
    assert!(parts.contains("name=\"a\""), "{parts}");
    for path in ["/kept", "/window"] {
        let out = load(path);
        assert_eq!(out.url, server.url(path));
        assert_eq!(out.text(), "here\n");
    }
}

#[test]
fn a_form_that_a_script_posts_to_another_site_takes_no_cookies_along() {
    let pages = Pages::new();
    let form = |to: &str| {
        Route::html(&format!(
            "<form method=post action='{to}'><input name=a value=1></form><script>document.forms[0].submit()</script>"
        ))
    };
    let other = pages.server(vec![("/echo", Route::EchoRequest)]);
    let (echo, start) = (other.url("/echo"), |next: &str| Route::With {
        content_type: "text/html",
        body: format!("<script>document.cookie='known=1; path=/'; location.href='{next}'</script>")
            .into_bytes(),
        headers: Vec::new(),
    });
    // The cookie is the one of the host that the form goes to.
    let server = pages.server(vec![("/form", form(&echo))]);
    let same = server.url("/form");
    let cross = same.replace("127.0.0.1", "localhost");
    assert_ne!(same, cross);
    for (page, sent) in [(same, true), (cross, false)] {
        let first = pages.server(vec![("/", start(&page))]);
        let out = pages.load(&first.url("/"), Options::default());
        let text = out.text();
        assert!(
            text.contains("POST /echo") && text.contains("a=1"),
            "{text}"
        );
        assert_eq!(text.contains("known=1"), sent, "{page}: {text}");
    }
}

#[test]
fn the_handlers_of_a_body_are_the_windows() {
    let pages = Pages::new();
    let html = r#"<body onload="console.log('loaded', this === window, event.type)" onresize="console.log('sized')">
    <script>
    console.log(window.onload === document.body.onload, typeof window.onload);
    dispatchEvent(new Event('resize'));
    document.body.dispatchEvent(new Event('resize'));
    document.body.onhashchange;
    document.body.onclick = () => console.log('clicked');
    console.log(window.onclick);
    document.body.click();
    </script>"#;
    let server = pages.server(vec![
        ("/", Route::html(html)),
        (
            "/alone",
            Route::html("<body onload=\"document.body.textContent = 'made'\"></body>"),
        ),
    ]);
    let out = pages.load(&server.url("/"), Options::default());
    assert_eq!(
        said(&out),
        [
            "true function",
            "sized",
            "null",
            "clicked",
            "loaded true load"
        ]
    );
    // One that has no script but this still runs it.
    let alone = pages.load(&server.url("/alone"), Options::default());
    assert_eq!(alone.text(), "made\n");
}

#[test]
fn a_page_whose_scripts_wipe_it_as_they_fail_says_so() {
    let pages = Pages::new();
    let words = "<p>Words the server sent, and a reader wants.</p>".repeat(5);
    let page =
        |script: &str| Route::html(&format!("<main>{words}</main><script>{script}</script>"));
    let server = pages.server(vec![
        ("/gone", page("document.body.textContent = ''; missing()")),
        (
            "/most",
            page("document.body.textContent = 'Something went wrong'; missing()"),
        ),
        ("/kept", page("missing()")),
        ("/emptied", page("document.body.textContent = ''")),
        (
            "/shell",
            Route::html("<div id=app></div><script>Promise.reject(new Error('no app'))</script>"),
        ),
        (
            "/styled",
            Route::html(&format!(
                "<style>main {{ display: none }}</style><main>{words}</main><p>Shown</p><script>missing()</script>"
            )),
        ),
    ]);
    let load = |path: &str| pages.load(&server.url(path), Options::default());
    for (path, why) in [
        ("/gone", "the text the server sent is gone: "),
        ("/most", "most of the text the server sent is gone: "),
        ("/shell", "the page shows no text: "),
    ] {
        let out = load(path);
        assert_eq!(out.state, LoadState::ScriptError, "{path}");
        assert_eq!(out.script_errors, 1, "{path}");
        let error = out.error.unwrap_or_default();
        assert!(error.contains(why), "{path}: {error}");
    }
    // An error that costs the page nothing is only counted, and a page may
    // empty itself on purpose.
    for (path, errors) in [("/kept", 1), ("/emptied", 0), ("/styled", 1)] {
        let out = load(path);
        assert_eq!(out.state, LoadState::Loaded, "{path}: {:?}", out.error);
        assert_eq!(out.script_errors, errors, "{path}");
        assert_eq!(out.error, None, "{path}");
    }
}

#[test]
fn canvas_has_clips_dashes_patterns_and_paths() {
    let pages = Pages::new();
    let html = r#"<canvas width=100 height=100></canvas><script>
    const canvas = document.querySelector('canvas'), c = canvas.getContext('2d');
    const at = (x, y) => [...c.getImageData(x, y, 1, 1).data].join();
    const clean = () => { c.reset(); };
    c.save(); c.beginPath(); c.rect(10, 10, 20, 20); c.clip();
    c.fillStyle = 'red'; c.fillRect(0, 0, 100, 100); c.restore();
    console.log('clip', at(15, 15), at(50, 50), at(5, 5));
    clean();
    c.clip(new Path2D('M0 0H100V100H0ZM40 40H60V60H40Z'), 'evenodd');
    c.fillRect(0, 0, 100, 100); console.log('rule', at(10, 10), at(50, 50));
    clean();
    c.roundRect(0, 0, 100, 100, 40); c.fill(); console.log('round', at(2, 2), at(50, 2), at(50, 50));
    clean();
    c.lineWidth = 10; c.setLineDash([20, 10]); c.moveTo(0, 50); c.lineTo(100, 50); c.stroke();
    console.log('dash', at(10, 50), at(25, 50), at(40, 50), c.getLineDash().join());
    c.setLineDash([1, 2, 3]); console.log(c.getLineDash().join());
    clean();
    c.moveTo(0, 0); c.arcTo(100, 0, 100, 100, 50); c.lineTo(100, 100); c.lineTo(0, 100); c.fill();
    console.log('arcTo', at(98, 2), at(10, 50), at(98, 90));
    clean();
    const tile = document.createElement('canvas'); tile.width = tile.height = 10;
    const t = tile.getContext('2d'); t.fillStyle = 'blue'; t.fillRect(0, 0, 5, 10);
    c.fillStyle = c.createPattern(tile, 'repeat'); c.fillRect(0, 0, 100, 50);
    c.fillStyle = c.createPattern(tile, 'no-repeat'); c.translate(0, 50); c.fillRect(0, 0, 100, 50);
    console.log('pattern', at(1, 1), at(7, 1), at(91, 41), at(1, 51), at(11, 51));
    clean();
    const g = c.createConicGradient(0, 50, 50); g.addColorStop(0, 'red'); g.addColorStop(0.5, 'red');
    g.addColorStop(0.5, 'blue'); g.addColorStop(1, 'blue'); c.fillStyle = g; c.fillRect(0, 0, 100, 100);
    console.log('conic', at(50, 90), at(50, 10));
    const r = c.createRadialGradient(50, 50, 20, 50, 50, 40); r.addColorStop(0, 'red'); r.addColorStop(1, 'blue');
    c.fillStyle = r; c.fillRect(0, 0, 100, 100); console.log('radial', at(50, 50), at(50, 95));
    clean();
    const p = new Path2D('m10 10h80v80h-80z'); p.addPath(new Path2D('M30 30H70V70H30Z'));
    console.log('in', c.isPointInPath(p, 50, 50), c.isPointInPath(p, 50, 50, 'evenodd'), c.isPointInPath(p, 5, 5), c.isPointInStroke(p, 10, 50));
    c.strokeStyle = 'red'; c.font = '40px sans-serif'; c.strokeText('H', 20, 60); c.fillText('H', NaN, 1);
    console.log('text', c.textBaseline, c.measureText('H') instanceof TextMetrics);
    c.moveTo(NaN, 0); c.lineTo(1e12, 1e12); c.stroke(); c.fill(); c.scale(Infinity, 1);
    console.log('odd', JSON.stringify(c.getTransform()), c.createPattern(new Image, 'repeat'));
    for (const f of [() => c.roundRect(0, 0, 1, 1, -1), () => c.arcTo(0, 0, 1, 1, -1), () => c.createPattern(tile, 'x')])
      try { f(); console.log('nothing thrown'); } catch (e) { console.log(e.name); }
    </script>"#;
    let server = pages.server(vec![("/", Route::html(html))]);
    let out = pages.load(&server.url("/"), Options::default());
    assert_eq!(
        said(&out),
        [
            "clip 255,0,0,255 0,0,0,0 0,0,0,0",
            "rule 0,0,0,255 0,0,0,0",
            "round 0,0,0,0 0,0,0,255 0,0,0,255",
            "dash 0,0,0,255 0,0,0,0 0,0,0,255 20,10",
            "1,2,3,1,2,3",
            "arcTo 0,0,0,0 0,0,0,255 0,0,0,255",
            "pattern 0,0,255,255 0,0,0,0 0,0,255,255 0,0,255,255 0,0,0,0",
            "conic 255,0,0,255 0,0,255,255",
            "radial 255,0,0,255 0,0,255,255",
            "in true false false true",
            "text alphabetic true",
            "odd {\"a\":1,\"b\":0,\"c\":0,\"d\":1,\"e\":0,\"f\":0} null",
            "RangeError",
            "IndexSizeError",
            "SyntaxError",
        ]
    );
}

/// Two pixels of red and two of blue, twice.
const PICTURE: &[u8] = b"\x89PNG\x0d\x0a\x1a\x0a\x00\x00\x00\x0dIHDR\x00\x00\x00\x04\x00\x00\x00\x02\x08\x02\x00\x00\x00\xf0\xca\xea4\x00\x00\x00\x13IDATx\xdac\xf8\xcf\xc0\x00D`\xe2?\x032\x07\x00g\xb2\x07\xf9\xf7\x92V\x82\x00\x00\x00\x00IEND\xaeB`\x82";

#[test]
fn canvas_draws_images_and_loads_no_others() {
    let pages = Pages::new();
    let picture = |headers: Vec<(&'static str, String)>| Route::With {
        content_type: "image/png",
        body: PICTURE.to_vec(),
        headers,
    };
    let other = pages.server(vec![
        (
            "/open.png",
            picture(vec![("access-control-allow-origin", "*".into())]),
        ),
        ("/closed.png", picture(Vec::new())),
    ]);
    let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = asked.clone();
    let html = r#"<canvas width=20 height=20></canvas><img id=shown src=unused.png><script>
    const c = document.querySelector('canvas').getContext('2d'), OTHER = 'ADDRESS';
    const at = (x, y) => [...c.getImageData(x, y, 1, 1).data].join();
    const load = (src, cross) => new Promise(done => {
      const image = new Image();
      if (cross !== undefined) image.crossOrigin = cross;
      image.onload = () => done(image);
      image.src = src;
    });
    (async () => {
      const own = await load('/own.png');
      console.log('size', own.naturalWidth, own.naturalHeight, own.width, shown.naturalWidth);
      c.drawImage(own, 0, 0); console.log('own', at(1, 1), at(2, 1), at(4, 1));
      c.reset(); c.drawImage(own, 2, 0, 2, 2, 0, 0, 20, 20); console.log('part', at(0, 0), at(19, 19));
      c.reset(); c.drawImage(await load(OTHER + '/open.png', 'anonymous'), 0, 0); console.log('open', at(1, 1));
      c.reset(); c.drawImage(await load(OTHER + '/closed.png', 'anonymous'), 0, 0); console.log('refused', at(1, 1));
      c.reset(); c.drawImage(await load(OTHER + '/closed.png'), 0, 0); console.log('closed', at(1, 1));
      const blob = await (await fetch('/own.png')).blob(), url = URL.createObjectURL(blob);
      c.reset(); c.drawImage(await load(url), 0, 0); console.log('blob', at(3, 0));
      c.reset(); c.drawImage(await createImageBitmap(blob, 2, 0, 2, 2), 0, 0); console.log('bitmap', at(0, 0), at(2, 0));
      const away = new OffscreenCanvas(5, 5), a = away.getContext('2d');
      a.fillStyle = 'rebeccapurple'; a.fillRect(0, 0, 5, 5);
      c.reset(); c.drawImage(away, 1, 1); console.log('offscreen', at(0, 0), at(5, 5), (await away.convertToBlob()).type);
      c.globalCompositeOperation = 'source-in'; c.fillStyle = 'hsl(120 100% 50%)'; c.fillRect(4, 4, 9, 9);
      console.log('within', at(2, 2), at(5, 5), at(8, 8));
      c.reset(); c.fillStyle = 'red'; c.fillRect(0, 0, 20, 20); c.globalCompositeOperation = 'copy'; c.clearRect(4.5, 4, 4, 4);
      console.log('cleared', at(6, 6), at(4, 2), at(15, 15));
      c.reset(); c.fillStyle = 'red'; c.fillRect(0, 0, 20, 20); c.globalCompositeOperation = 'destination-out';
      c.scale(5, 5); c.font = '5px sans-serif'; c.fillText('\u2588H', 0, 4);
      console.log('cut out', c.getImageData(0, 0, 20, 20).data.some((v, i) => i % 4 === 3 && v === 0));
      c.reset(); c.drawImage(await load('/missing.png'), 0, 0); c.drawImage(document.createElement('video'), 0, 0);
      const none = document.createElement('canvas'); none.width = 0; c.drawImage(none, 0, 0);
      console.log('nothing', at(0, 0));
      for (const f of [() => c.drawImage({}, 0, 0), () => c.drawImage(own, 1)])
        try { f(); console.log('nothing thrown'); } catch (e) { console.log(e.name); }
    })();
    </script>"#
        .replace("ADDRESS", &other.base());
    let server = pages.server(vec![
        ("/", Route::html(&html)),
        ("/own.png", picture(Vec::new())),
        (
            "/unused.png",
            Route::answer(move |_, _, _| {
                counted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                (200, String::new())
            }),
        ),
    ]);
    let out = pages.load(&server.url("/"), Options::default());
    assert_eq!(
        said(&out),
        [
            "size 4 2 4 0",
            "own 255,0,0,255 0,0,255,255 0,0,0,0",
            "part 0,0,255,255 0,0,255,255",
            "open 255,0,0,255",
            "refused 0,0,0,0",
            "closed 0,0,0,0",
            "blob 0,0,255,255",
            "bitmap 0,0,255,255 0,0,0,0",
            "offscreen 0,0,0,0 102,51,153,255 image/png",
            "within 0,0,0,0 0,255,0,255 0,0,0,0",
            "cleared 0,0,0,0 255,0,0,255 255,0,0,255",
            "cut out true",
            "nothing 0,0,0,0",
            "TypeError",
            "TypeError",
        ]
    );
    assert_eq!(asked.load(std::sync::atomic::Ordering::Relaxed), 0);
}

/// Rectangles of whole pixels are filled without the drawing engine, and come
/// out as the engine has them.
#[test]
fn a_see_through_rectangle_is_blended() {
    let pages = Pages::new();
    let html = r#"<script>
    for (const under of ['', '#fff', '#204060', 'rgba(200, 30, 60, 0.4)']) {
      const [filled, drawn] = [1, 2].map(way => {
        const c = Object.assign(document.createElement('canvas'), { width: 8, height: 8 }).getContext('2d');
        if (under) { c.fillStyle = under; c.fillRect(0, 0, 4, 8); }
        c.fillStyle = 'rgba(20, 90, 200, 0.7)'; c.globalAlpha = 0.5;
        if (way === 1) c.fillRect(2, 2, 4, 4); else { c.beginPath(); c.rect(2, 2, 4, 4); c.fill(); }
        return c.getImageData(0, 0, 8, 8).data;
      });
      console.log(Math.max(...filled.map((v, i) => Math.abs(v - drawn[i]))) <= 2, filled.some(v => v));
    }
    </script>"#;
    let server = pages.server(vec![("/", Route::html(html))]);
    let out = pages.load(&server.url("/"), Options::default());
    assert_eq!(said(&out), ["true true"; 4]);
}

#[test]
fn canvas_works_in_a_worker() {
    let pages = Pages::new();
    let worker = r#"onmessage = async () => {
      const canvas = new OffscreenCanvas(4, 4), c = canvas.getContext('2d');
      c.fillStyle = 'lime'; c.fillRect(0, 0, 2, 2);
      const copy = await createImageBitmap(await (await fetch('/own.png')).blob());
      c.drawImage(copy, 0, 2);
      postMessage([copy.width, ...c.getImageData(1, 1, 1, 1).data, ...c.getImageData(1, 3, 1, 1).data].join());
    };"#;
    let server = pages.server(vec![
        (
            "/",
            Route::html(
                "<script>const w = new Worker('/w.js'); w.onmessage = e => { console.log(e.data); w.terminate(); }; w.postMessage(1);</script>",
            ),
        ),
        ("/w.js", Route::script(worker)),
        (
            "/own.png",
            Route::Body {
                content_type: "image/png",
                body: PICTURE.to_vec(),
                status: 200,
            },
        ),
    ]);
    let out = pages.load(
        &server.url("/"),
        Options {
            settle: Duration::from_secs(5),
            ..Options::default()
        },
    );
    assert_eq!(said(&out), ["4,0,255,0,255,255,0,0,255"]);
}

/// zone.js, which Angular runs on, puts its own functions over those of
/// `EventTarget` and over the handlers of `XMLHttpRequest`, and calls the
/// ones it found on every kind of target.
#[test]
fn a_library_may_wrap_what_event_targets_listen_with() {
    let pages = Pages::new();
    let html = r#"<script>
    const proto = EventTarget.prototype, add = proto.addEventListener, made = Symbol();
    proto[made] = add;
    proto.addEventListener = function (type, fn, ...rest) {
      return add.call(this, type, function (e) { console.log('wrapped', type); return fn.call(this, e); }, ...rest);
    };
    const kept = Object.getOwnPropertyDescriptor(XMLHttpRequest.prototype, 'onreadystatechange');
    const own = Symbol();
    Object.defineProperty(XMLHttpRequest.prototype, 'onreadystatechange', {configurable: true,
      get() { return this[own]; },
      set(fn) { kept.set.call(this, null); this[own] = fn; this[made]('readystatechange', fn); }});
    const x = new XMLHttpRequest();
    console.log(x instanceof XMLHttpRequestEventTarget, x instanceof EventTarget, String(x), 'onload' in x, x.onload,
      x.upload instanceof XMLHttpRequestUpload, Object.getPrototypeOf(XMLHttpRequestEventTarget.prototype) === proto);
    const states = [];
    x.onreadystatechange = function (e) { states.push(this.readyState, e.target === x); };
    x.addEventListener('load', () => console.log('got', x.responseText, states.join()));
    x.onloadend = () => console.log('over');
    x.open('GET', '/data'); x.send();
    const signal = new AbortController(), target = new EventTarget();
    signal.signal.addEventListener('abort', () => console.log('aborted'));
    target[made]('ping', () => console.log('ping'), {once: true});
    target.dispatchEvent(new Event('ping')); target.dispatchEvent(new Event('ping'));
    signal.abort();
    for (const f of [() => add.call({}, 'x', () => {}), () => new XMLHttpRequestEventTarget, () => new XMLHttpRequestUpload])
      try { f(); console.log('nothing thrown'); } catch (e) { console.log(e.name, e.message); }
    console.log(/native code/.test(add));
    </script>"#;
    let server = pages.server(vec![
        ("/", Route::html(html)),
        ("/data", Route::text("text/plain", "hello")),
    ]);
    let out = pages.load(&server.url("/"), Options::default());
    assert_eq!(
        said(&out),
        [
            "true true [object XMLHttpRequest] true null true true",
            "ping",
            "wrapped abort",
            "aborted",
            "TypeError Illegal invocation",
            "TypeError Illegal constructor",
            "TypeError Illegal constructor",
            "true",
            "wrapped load",
            "got hello 1,true,2,true,3,true,4,true",
            "over",
        ]
    );
}

#[test]
fn a_slow_image_does_not_hold_the_page() {
    let pages = Pages::new();
    let slow = || Route::Chunked {
        content_type: "image/png",
        chunks: vec![(20_000, PICTURE.to_vec())],
    };
    let html = r#"<canvas></canvas><script>
    const c = document.querySelector('canvas').getContext('2d');
    for (const src of ['/1.png', '/2.png']) { const i = new Image(); i.src = src; c.drawImage(i, 0, 0); }
    console.log('went on');
    </script>"#;
    let server = pages.server(vec![
        ("/", Route::html(html)),
        ("/1.png", slow()),
        ("/2.png", slow()),
    ]);
    let started = Instant::now();
    let out = pages.load(&server.url("/"), Options::default());
    assert_eq!(out.state, LoadState::Loaded, "{:?}", out.error);
    assert_eq!(said(&out), ["went on"]);
    assert!(started.elapsed() < Duration::from_secs(6));
}
