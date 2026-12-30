//! Dedicated workers end to end: a page's `new Worker` starts a thread
//! with an isolate of its own, and the two talk through `postMessage`,
//! until the load ends them.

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

    /// Load `url`, keeping the page for `settle` milliseconds after its
    /// load event, which is when a worker's answers arrive.
    fn load(&self, url: &str, settle: u64) -> LoadOutcome {
        self.load_with(url, settle, Options::default())
    }

    fn load_with(&self, url: &str, settle: u64, options: Options) -> LoadOutcome {
        load(
            self.runtime.handle(),
            url,
            &Options {
                settle: Duration::from_millis(settle),
                ..options
            },
        )
    }
}

/// What the page wrote into its `<pre id="out">`.
fn out(outcome: &LoadOutcome) -> String {
    outcome.text().trim_end().to_owned()
}

/// What the page said, one line an entry.
fn said(outcome: &LoadOutcome) -> Vec<&str> {
    outcome
        .console
        .iter()
        .map(|entry| entry.text.as_str())
        .collect()
}

/// A page that makes a worker from `made`, and writes what it hears into
/// its `<pre id="out">`, one line an event.
fn page(made: &str, more: &str) -> String {
    format!(
        r#"<body><pre id="out"></pre><script>
const out = document.getElementById('out');
const say = text => {{ out.textContent += text + '\n'; }};
const worker = {made};
worker.onmessage = event => say('heard ' + JSON.stringify(event.data));
worker.onmessageerror = () => say('messageerror');
worker.onerror = event => say(event instanceof ErrorEvent
  ? 'error ' + [event.message, event.filename, event.lineno > 0, event.colno > 0].join('|')
  : 'failed');
const caught = f => {{ try {{ f(); return 'nothing was thrown'; }} catch (e) {{ return e.name + ': ' + e.message; }} }};
{more}
</script></body>"#
    )
}

/// Lines of `text`, in order, with the empty last one left out.
fn lines(text: String) -> Vec<String> {
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    if lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }
    lines
}

/// A worker that says what it is, and answers a message with what it
/// was told and where it is.
const ECHO: &str = r#"console.log('worker', JSON.stringify([self === globalThis, typeof document]));
onmessage = event => postMessage([event.data, location.pathname, self === globalThis, typeof document, name]);"#;

#[test]
fn a_worker_runs_on_its_own_thread_and_talks_to_its_page() {
    let pages = Pages::new();
    let server = pages.server(vec![
        ("/worker.js", Route::script(ECHO)),
        (
            "/page",
            Route::html(&page(
                "new Worker('/worker.js')",
                r#"
say('shape ' + JSON.stringify([typeof Worker, worker instanceof Worker, worker instanceof EventTarget,
  Object.getPrototypeOf(Worker.prototype) === EventTarget.prototype, worker.onmessage !== null,
  worker.onerror !== null, Worker.length, worker.postMessage.length]));
const fresh = new Worker('/worker.js');
say('fresh ' + JSON.stringify([fresh.onmessage, fresh.onerror, fresh.onmessageerror, fresh instanceof Worker]));
fresh.terminate();
worker.postMessage('hi');
const named = new Worker('/worker.js', {name: 'counter'});
named.onmessage = event => { say('named ' + event.data[4]); named.terminate(); };
named.postMessage(1);
"#,
            )),
        ),
    ]);
    let outcome = pages.load(&server.url("/page"), 400);
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    let mut heard = lines(out(&outcome));
    // Two workers answer in whatever order their threads get there.
    let mut answers = heard.split_off(2);
    answers.sort();
    assert_eq!(
        heard,
        [
            r#"shape ["function",true,true,true,true,true,1,1]"#,
            r#"fresh [null,null,null,true]"#,
        ]
    );
    assert_eq!(
        answers,
        [
            r#"heard ["hi","/worker.js",true,"undefined",""]"#,
            "named counter",
        ]
    );
    // What a worker says on the console, the page's console says.
    assert_eq!(
        said(&outcome),
        [
            r#"worker [true,"undefined"]"#,
            r#"worker [true,"undefined"]"#
        ]
    );
}

#[test]
fn a_module_worker_imports_its_own_graph() {
    let pages = Pages::new();
    let server = pages.server(vec![
        (
            "/lib.mjs",
            Route::script("export const twice = n => n * 2; export default 'default';"),
        ),
        (
            "/worker.mjs",
            Route::script(
                r#"import answer, {twice} from './lib.mjs';
postMessage([twice(21), answer, typeof importScripts, typeof document]);"#,
            ),
        ),
        (
            "/page",
            Route::html(&page("new Worker('/worker.mjs', {type: 'module'})", "")),
        ),
    ]);
    let outcome = pages.load(&server.url("/page"), 400);
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    assert_eq!(
        lines(out(&outcome)),
        [r#"heard [42,"default","function","undefined"]"#],
        "console: {:?}",
        said(&outcome)
    );
    assert!(said(&outcome).is_empty(), "{:?}", said(&outcome));
}

#[test]
fn a_worker_made_from_a_blob_runs() {
    let pages = Pages::new();
    let server = pages.server(vec![(
        "/page",
        Route::html(&page(
            r#"new Worker(URL.createObjectURL(new Blob(["postMessage(['from a blob', location.protocol, typeof document])"], {type: 'text/javascript'})))"#,
            "",
        )),
    )]);
    let outcome = pages.load(&server.url("/page"), 400);
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    assert_eq!(
        lines(out(&outcome)),
        [r#"heard ["from a blob","blob:","undefined"]"#]
    );
}

#[test]
fn a_worker_imports_scripts_waits_and_fetches() {
    let pages = Pages::new();
    let server = pages.server(vec![
        (
            "/lib.js",
            Route::script("function double(n) { return n * 2; }"),
        ),
        (
            "/data.json",
            Route::text("application/json", r#"{"answer": 42}"#),
        ),
        (
            "/worker.js",
            Route::script(
                r#"importScripts('/lib.js');
setTimeout(() => postMessage(['later', double(4)]), 30);
fetch('/data.json').then(r => r.json()).then(v => postMessage(['fetched', v.answer]));
postMessage(['start', typeof setInterval, typeof atob, typeof navigator.language]);"#,
            ),
        ),
        ("/page", Route::html(&page("new Worker('/worker.js')", ""))),
    ]);
    let outcome = pages.load(&server.url("/page"), 500);
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    let mut heard = lines(out(&outcome));
    heard.sort();
    assert_eq!(
        heard,
        [
            r#"heard ["fetched",42]"#,
            r#"heard ["later",8]"#,
            r#"heard ["start","function","function","string"]"#,
        ],
        "console: {:?}",
        said(&outcome)
    );
}

#[test]
fn an_error_nobody_catches_in_a_worker_reaches_its_page() {
    let pages = Pages::new();
    let server = pages.server(vec![
        (
            "/throws.js",
            Route::script("postMessage('before');\nnull.x;"),
        ),
        ("/page", Route::html(&page("new Worker('/throws.js')", ""))),
    ]);
    let url = server.url("/page");
    let outcome = pages.load(&url, 400);
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    let heard = lines(out(&outcome));
    let error = heard[1].replace(&url.replace("/page", ""), "<origin>");
    assert_eq!(heard[0], r#"heard "before""#);
    assert_eq!(
        error,
        "error Cannot read properties of null (reading 'x')|<origin>/throws.js|true|true"
    );
    // Unless a handler cancels it, the page's console says it too.
    assert_eq!(
        said(&outcome),
        ["Uncaught TypeError: Cannot read properties of null (reading 'x')"]
    );
}

#[test]
fn a_handler_on_the_worker_keeps_its_error_off_the_console() {
    let pages = Pages::new();
    let server = pages.server(vec![
        ("/throws.js", Route::script("undefined.later();")),
        (
            "/page",
            Route::html(r#"<body><pre id="out"></pre><script>
const out = document.getElementById('out');
const worker = new Worker('/throws.js');
worker.onerror = event => { out.textContent += 'error ' + event.message + ' ' + (event.error === null) + '\n'; event.preventDefault(); };
worker.onmessageerror = () => { out.textContent += 'messageerror\n'; };
</script></body>"#),
        ),
    ]);
    let outcome = pages.load(&server.url("/page"), 400);
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    assert_eq!(
        lines(out(&outcome)),
        ["error Cannot read properties of undefined (reading 'later') true"]
    );
    assert!(said(&outcome).is_empty(), "{:?}", said(&outcome));
}

#[test]
fn a_worker_whose_script_cannot_be_had_fires_error() {
    let pages = Pages::new();
    let server = pages.server(vec![
        (
            "/plain.js",
            Route::text("text/plain", "postMessage('never')"),
        ),
        ("/page", Route::html(&page("new Worker('/missing.js')", ""))),
    ]);
    let outcome = pages.load(&server.url("/page"), 300);
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    assert_eq!(lines(out(&outcome)), ["failed"]);
    let said: Vec<String> = said(&outcome)
        .iter()
        .map(|text| text.replace(&server.base(), "<origin>"))
        .collect();
    assert_eq!(
        said,
        [
            "Failed to load resource: the server responded with a status of 404 (Not Found)",
            "refused to execute <origin>/missing.js: its MIME type (text/plain) is not executable",
        ]
    );
}

#[test]
fn a_worker_ends_when_its_page_terminates_it() {
    let pages = Pages::new();
    let server = pages.server(vec![
        (
            "/ticks.js",
            Route::script("let n = 0; setInterval(() => postMessage(++n), 5);"),
        ),
        (
            "/page",
            Route::html(
                r#"<body><pre id="out">none</pre><script>
const out = document.getElementById('out');
const worker = new Worker('/ticks.js');
let count = 0;
worker.onmessage = event => {
  count++;
  out.textContent = 'count ' + count;
  if (count === 2) worker.terminate();
};
</script></body>"#,
            ),
        ),
    ]);
    // The interval would keep the load waiting for good, if the worker
    // were not ended.
    let started = Instant::now();
    let outcome = pages.load(&server.url("/page"), 2_000);
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(out(&outcome), "count 2");
}

#[test]
fn a_page_and_its_worker_may_talk_back_and_forth() {
    let pages = Pages::new();
    let server = pages.server(vec![
        (
            "/echo.js",
            Route::script("onmessage = event => postMessage(event.data + 1);"),
        ),
        (
            "/page",
            Route::html(&page(
                "new Worker('/echo.js')",
                "worker.onmessage = event => {
  if (event.data < 50) worker.postMessage(event.data);
  else say('reached ' + event.data);
};
// Long after the worker has gone quiet.
setTimeout(() => worker.postMessage(0), 100);",
            )),
        ),
    ]);
    let started = Instant::now();
    let outcome = pages.load(&server.url("/page"), 400);
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    // Once the last answer is in, nothing is left to wait for.
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(out(&outcome), "reached 50");
}

#[test]
fn a_runaway_worker_is_stopped_by_its_budget() {
    let pages = Pages::new();
    let server = pages.server(vec![
        ("/forever.js", Route::script("for (;;) {}")),
        (
            "/page",
            Route::html(&page("new Worker('/forever.js')", "say('made');")),
        ),
    ]);
    let started = Instant::now();
    let outcome = pages.load_with(
        &server.url("/page"),
        400,
        Options {
            budget: Budget {
                script_time: Duration::from_millis(200),
                ..Budget::default()
            },
            ..Options::default()
        },
    );
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(out(&outcome), "made");
    // A stopped script is not an error the page hears, but it is on the
    // console.
    let worker = server.url("/forever.js");
    assert_eq!(
        said(&outcome),
        [format!(
            "Stopped a worker: it ran a script past the 200 ms one may take ({worker})"
        )]
    );
}

#[test]
fn a_runaway_worker_is_stopped_when_its_page_terminates_it() {
    let pages = Pages::new();
    let server = pages.server(vec![
        ("/forever.js", Route::script("for (;;) {}")),
        (
            "/page",
            Route::html(
                r#"<body><pre id="out"></pre><script>
const out = document.getElementById('out');
const worker = new Worker('/forever.js');
setTimeout(() => { worker.terminate(); out.textContent = 'terminated'; }, 100);
</script></body>"#,
            ),
        ),
    ]);
    let started = Instant::now();
    let outcome = pages.load(&server.url("/page"), 400);
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    // Well inside the ten seconds one script may take.
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(out(&outcome), "terminated");
}

#[test]
fn what_crosses_between_a_page_and_its_worker_is_cloned() {
    let pages = Pages::new();
    let server = pages.server(vec![
        (
            "/worker.js",
            Route::script(
                r#"onmessage = event => {
  const data = event.data;
  if ('moved' in data) return postMessage([data.moved instanceof ArrayBuffer, data.moved.byteLength]);
  postMessage([data.map.get('k'), data.bytes[1], data.list[1].a, data.map instanceof Map, data.bytes instanceof Uint8Array]);
  postMessage(new Map([['w', 7]]));
};"#,
            ),
        ),
        (
            "/page",
            Route::html(r#"<body><pre id="out"></pre><script>
const out = document.getElementById('out');
const say = text => { out.textContent += text + '\n'; };
const worker = new Worker('/worker.js');
worker.onmessage = event => say(event.data instanceof Map ? 'map ' + event.data.get('w') : 'heard ' + JSON.stringify(event.data));
const caught = f => { try { f(); return 'nothing was thrown'; } catch (e) { return e.name; } };
say('refused ' + caught(() => worker.postMessage(() => 1)) + ' ' + caught(() => worker.postMessage({}, [{}])));
worker.postMessage({map: new Map([['k', 1]]), bytes: new Uint8Array([5, 6]), list: [1, {a: 2}]});
const moved = new ArrayBuffer(8);
worker.postMessage({moved}, [moved]);
say('detached ' + moved.byteLength);
</script></body>"#),
        ),
    ]);
    let outcome = pages.load(&server.url("/page"), 400);
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    let mut heard = lines(out(&outcome));
    let refused = heard.remove(0);
    let detached = heard.remove(0);
    heard.sort();
    assert_eq!(refused, "refused DataCloneError TypeError");
    assert_eq!(detached, "detached 0");
    assert_eq!(
        heard,
        [r#"heard [1,6,2,true,true]"#, r#"heard [true,8]"#, "map 7",]
    );
}

#[test]
fn the_constructor_refuses_what_a_browser_refuses() {
    let pages = Pages::new();
    let server = pages.server(vec![(
        "/page",
        Route::html(&page(
            "new Worker('/worker.js')",
            r#"
say('type ' + caught(() => new Worker('/worker.js', {type: 'nope'})));
say('url ' + caught(() => new Worker('http://')));
say('classic ' + (new Worker('/worker.js', {type: 'classic'}) instanceof Worker));
say('after ' + caught(() => worker.postMessage('later')) + ' ' + caught(() => worker.terminate()) + ' ' + caught(() => worker.terminate()));
worker.terminate();
"#,
        )),
    )]);
    let outcome = pages.load(&server.url("/page"), 200);
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    let heard = lines(out(&outcome));
    assert_eq!(
        heard[0],
        "type TypeError: Failed to construct 'Worker': Unknown worker type 'nope'."
    );
    assert!(heard[1].starts_with("url TypeError:"), "{heard:?}");
    assert_eq!(
        &heard[2..],
        [
            "classic true",
            "after nothing was thrown nothing was thrown nothing was thrown",
        ]
    );
}

#[test]
fn a_load_always_waits_for_a_worker_to_handle_what_the_page_posted() {
    let pages = Pages::new();
    let server = pages.server(vec![
        (
            "/worker.js",
            Route::script(
                r#"onmessage = event => {
  postMessage(['now', event.data]);
  Promise.resolve().then(() => postMessage(['microtask', event.data]));
  setTimeout(() => postMessage(['timer', event.data]), 30);
};"#,
            ),
        ),
        (
            "/page",
            Route::html(&page(
                "new Worker('/worker.js')",
                "worker.postMessage('ping');",
            )),
        ),
    ]);
    let url = server.url("/page");
    // No settle time at all: the message is handled, and what that runs
    // at once, and in its microtasks, is waited for. What the worker then
    // schedules waits as long as the load settles, as the page's own does.
    let now = pages.load_with(&url, 0, Options::default());
    assert_eq!(now.state, LoadState::Loaded, "{:?}", now.error);
    // On a slow machine the timer may be due before that is over.
    let heard = lines(out(&now));
    assert!(
        heard.starts_with(&[
            r#"heard ["now","ping"]"#.into(),
            r#"heard ["microtask","ping"]"#.into()
        ]),
        "{heard:?}, console: {:?}",
        said(&now)
    );
    let settled = pages.load(&url, 10_000);
    assert_eq!(
        lines(out(&settled)),
        [
            r#"heard ["now","ping"]"#,
            r#"heard ["microtask","ping"]"#,
            r#"heard ["timer","ping"]"#,
        ],
        "console: {:?}",
        said(&settled)
    );
}

#[test]
fn a_workers_own_timers_wait_only_as_long_as_the_load_settles() {
    let pages = Pages::new();
    let server = pages.server(vec![
        (
            "/worker.js",
            Route::script(
                "setTimeout(() => postMessage('quick'), 20); setTimeout(() => postMessage('late'), 1200);",
            ),
        ),
        ("/page", Route::html(&page("new Worker('/worker.js')", ""))),
    ]);
    let url = server.url("/page");
    // The worker's start and its script come out of the time to settle too,
    // so that leaves room for a slow machine.
    let short = pages.load(&url, 800);
    assert_eq!(short.state, LoadState::Loaded, "{:?}", short.error);
    // The load did not sit out the worker's late timer.
    assert_eq!(lines(out(&short)), [r#"heard "quick""#]);
    // It is over once the worker is quiet, not when the time is.
    let long = pages.load(&url, 10_000);
    assert_eq!(lines(out(&long)), [r#"heard "quick""#, r#"heard "late""#]);
}

#[test]
fn the_last_a_worker_says_is_heard() {
    let pages = Pages::new();
    let server = pages.server(vec![
        (
            "/worker.js",
            Route::script("setTimeout(() => postMessage('last'), 2)"),
        ),
        ("/page", Route::html(&page("new Worker('/worker.js')", ""))),
    ]);
    // It goes quiet right after, at any point of what the page is at.
    for _ in 0..150 {
        let outcome = pages.load(&server.url("/page"), 10_000);
        assert_eq!(outcome.error, None);
        assert_eq!(lines(out(&outcome)), [r#"heard "last""#]);
    }
}

#[test]
fn a_page_may_be_told_to_have_no_workers() {
    let pages = Pages::new();
    let server = pages.server(vec![(
        "/page",
        Route::html(
            r#"<body><pre id="out"></pre><script>
document.getElementById('out').textContent = [typeof Worker, typeof WebSocket, typeof EventTarget].join(' ');
</script></body>"#,
        ),
    )]);
    let outcome = pages.load_with(
        &server.url("/page"),
        100,
        Options {
            workers: false,
            ..Options::default()
        },
    );
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    assert_eq!(out(&outcome), "undefined function function");
}
