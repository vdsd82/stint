//! Frames end to end: what a page's `iframe` elements show loads as
//! documents of their own, in realms of their own, before the page says it
//! has loaded, and the page reaches them as a browser lets it: freely when
//! they are of one origin, and by message alone when they are not.

use std::time::Duration;

use stint_core::{LoadOutcome, LoadState, Options, load};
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

    /// A server on the runtime. Each is an origin of its own, by its port.
    fn server(&self, routes: Vec<(&str, Route)>) -> FixtureServer {
        self.runtime
            .block_on(FixtureServer::start(routes))
            .expect("the fixture server")
    }

    /// Load `url` with its frames shown, keeping the page for `settle`
    /// milliseconds after its load event.
    fn load(&self, url: &str, settle: u64) -> LoadOutcome {
        self.load_with(
            url,
            settle,
            Options {
                frames: true,
                ..Options::default()
            },
        )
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

/// What the page wrote, as text: one line an entry.
fn lines(outcome: &LoadOutcome) -> Vec<String> {
    let mut lines: Vec<String> = outcome.text().lines().map(str::to_owned).collect();
    lines.retain(|line| !line.is_empty());
    lines
}

/// What the page said, anywhere in its frames, with the servers' ports
/// left out of what they name.
fn said(outcome: &LoadOutcome, servers: &[&FixtureServer]) -> Vec<String> {
    outcome
        .console
        .iter()
        .map(|entry| {
            servers.iter().fold(entry.text.clone(), |text, server| {
                text.replace(&server.base(), "<origin>")
            })
        })
        .collect()
}

/// A page that says what it finds into its `<pre id="out">`.
const SAY: &str = r#"function say(text) { document.getElementById('out').textContent += text + '\n'; }
const caught = f => { try { return String(f()); } catch (e) { return e.name; } };"#;

/// A page that writes `script` into its `<pre id="out">`, with `before`
/// between the two.
fn page(before: &str, script: &str) -> String {
    format!(
        r#"<body><pre id="out"></pre>{before}<script>
{SAY}
{script}
</script></body>"#
    )
}

#[test]
fn a_frame_shows_what_its_iframe_names_and_the_page_reaches_it() {
    let pages = Pages::new();
    let server = pages.server(vec![
        (
            "/child",
            Route::html(
                r#"<body><h1>Child</h1><script>
parent.say('child ' + [parent === top, parent !== window, parent.frames.length,
  parent.document.getElementById('f') === frameElement, frameElement.id, window.length,
  document.URL, parent.document.readyState].join('|'));
parent.postMessage('hello', '/');
</script></body>"#,
            ),
        ),
        (
            "/page",
            Route::html(&page(
                r#"<p>Before</p><iframe id="f" src="/child"></iframe><p>After</p>"#,
                r#"
const f = document.getElementById('f');
say('at parse ' + [f.contentWindow === null, f.contentDocument === null, window.length,
  window.frames === window, frames[0] === f.contentWindow, frames.length,
  f.contentWindow.parent === window, f.contentWindow.top === window,
  f.contentDocument === f.contentWindow.document, f.contentWindow.document.body.innerHTML,
  f.contentWindow.document.URL, f.contentWindow.location.href].join('|'));
f.onload = () => say('iframe load ' + [f.contentWindow.document.readyState,
  f.contentDocument.body.querySelector('h1').textContent].join('|'));
window.addEventListener('message', event => say('message ' + [event.data, event.origin,
  event.source === f.contentWindow, event.source === window, event instanceof MessageEvent].join('|')));
window.onload = () => say('window load ' + [document.readyState,
  f.contentWindow.document.readyState].join('|'));
"#,
            )),
        ),
    ]);
    let outcome = pages.load(&server.url("/page"), 200);
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    assert!(outcome.console.is_empty(), "{:?}", outcome.console);
    assert_eq!(
        lines(&outcome),
        [
            "at parse false|false|1|true|true|1|true|true|true||about:blank|about:blank".to_owned(),
            format!(
                "child true|true|1|true|f|0|{}|interactive",
                server.url("/child")
            ),
            "iframe load complete|Child".to_owned(),
            "window load complete|complete".to_owned(),
            format!("message hello|{}|true|false|true", server.base()),
            // Then the page's own text, with the frame's where it is.
            "Before".to_owned(),
            "Child".to_owned(),
            "After".to_owned(),
        ]
    );
    // The frame's address is among the page's.
    assert_eq!(outcome.frames, [server.url("/child")]);
    // Its document is where the page shows it.
    let html = outcome.html();
    let frame = html.find("<iframe").expect("the iframe");
    let before = html[..frame].contains("Before");
    let child = html[frame..]
        .find("<h1>Child</h1>")
        .expect("Child in the frame");
    let after = html[frame + child..].contains("After");
    assert!(before && after, "{html}");
}

#[test]
fn a_frame_of_another_origin_is_reached_by_message_alone() {
    let pages = Pages::new();
    let other = pages.server(vec![(
        "/far",
        Route::html(
            r#"<body><h1>Far</h1><script>
const caught = f => { try { return String(f()); } catch (e) { return e.name; } };
parent.postMessage({ said: 'from far', parentDocument: caught(() => parent.document),
  parentLocation: caught(() => parent.location.href), frameElement: frameElement === null,
  topLocation: caught(() => top.location.href), source: parent !== window }, '*');
window.addEventListener('message', event => parent.postMessage(
  { back: event.data, origin: event.origin, source: event.source === window }, '*'));
</script></body>"#,
        ),
    )]);
    let far = other.base();
    let server = pages.server(vec![(
        "/page",
        Route::html(&page(
            &format!(r#"<iframe id="f" src="{far}/far"></iframe>"#),
            &format!(
                r#"
const f = document.getElementById('f');
const early = f.contentWindow;
say('at parse ' + [f.contentWindow === null, f.contentDocument === null, window.length,
  f.contentWindow.document.URL, String(frames[0].document.body), frames[0].location.href,
  typeof frames[0].postMessage, frames[0].closed, frames[0].length, frames[0] === f.contentWindow,
  frames[0].parent === window, frames[0].top === window, String(frames[0])].join('|'));
window.addEventListener('message', event => {{
  say('message ' + [JSON.stringify(event.data), event.origin, event.source === f.contentWindow].join('|'));
  if (event.data.said) f.contentWindow.postMessage('ping', '{far}');
}});
f.onload = () => say('iframe load ' + [f.contentDocument, caught(() => f.contentWindow.document.body),
  caught(() => frames[0].document.title), caught(() => early.document.body.innerHTML),
  caught(() => early.location.href), typeof f.contentWindow.postMessage, f.contentWindow.closed].join('|'));
"#,
            ),
        )),
    )]);
    let outcome = pages.load(&server.url("/page"), 300);
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    assert!(outcome.console.is_empty(), "{:?}", outcome.console);
    let from_far = r#"{"said":"from far","parentDocument":"SecurityError","parentLocation":"SecurityError","frameElement":true,"topLocation":"SecurityError","source":true}"#;
    assert_eq!(
        lines(&outcome),
        [
            "at parse false|false|1|about:blank|[object HTMLBodyElement]|about:blank|function|false|0|true|true|true|[object Window]"
                .to_owned(),
            // `contentDocument` is null, which a list shows as nothing.
            "iframe load |SecurityError|SecurityError||about:blank|function|false".to_owned(),
            format!("message {from_far}|{far}|true"),
            format!(
                r#"message {{"back":"ping","origin":"{}","source":false}}|{far}|true"#,
                server.base()
            ),
            // The page shows the frame's text where the frame is.
            "Far".to_owned(),
        ]
    );
    assert_eq!(outcome.frames, [format!("{far}/far")]);
    assert!(outcome.text().contains("Far"), "{}", outcome.text());
}

/// A page that shows the frame `src` and notes in the top window when
/// its `iframe` has loaded and when its own window has.
fn showing(src: &str, title: &str, script: &str) -> String {
    format!(
        r#"<body><h2>{title}</h2><script>
top.order.push('{title} script');
{script}
window.addEventListener('load', () => top.order.push('{title} window load'));
</script><iframe id="f" src="{src}"></iframe><script>
document.getElementById('f').onload = () => top.order.push('{title} iframe load|' + document.readyState
  + '|' + document.getElementById('f').contentWindow.document.readyState);
</script></body>"#
    )
}

#[test]
fn frames_nest_and_the_innermost_loads_first() {
    let pages = Pages::new();
    let server = pages.server(vec![
        (
            "/top",
            Route::html(&format!(
                r#"<body><h2>Top</h2><pre id="out"></pre><script>
{SAY}
const order = window.order = [];
window.addEventListener('load', () => {{
  order.push('top window load');
  document.getElementById('out').textContent += order.join('\n');
}});
</script><iframe id="f" src="/middle"></iframe><script>
document.getElementById('f').onload = () => order.push('top iframe load|' + document.readyState
  + '|' + document.getElementById('f').contentWindow.document.readyState);
</script></body>"#
            )),
        ),
        (
            "/middle",
            Route::html(&showing(
                "/inner",
                "middle",
                "top.say('middle sees ' + [window.length, parent.frames.length, parent === top, top.order.length].join('|'));",
            )),
        ),
        (
            "/inner",
            Route::html(
                r#"<body><h3>Inner</h3><script>
top.order.push('inner script ' + [top === parent, parent !== top, parent.parent === top,
  top.document.getElementById('f').contentWindow === parent, window.top.frames.length,
  window.top.frames[0].frames.length, parent.frames[0] === window,
  parent.document.getElementById('f') === frameElement].join('|'));
window.addEventListener('load', () => top.order.push('inner window load'));
</script></body>"#,
            ),
        ),
    ]);
    let outcome = pages.load(&server.url("/top"), 200);
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    assert!(outcome.console.is_empty(), "{:?}", outcome.console);
    assert_eq!(
        outcome.frames,
        [server.url("/middle"), server.url("/inner")]
    );
    assert_eq!(
        lines(&outcome),
        [
            "Top".to_owned(),
            "middle sees 0|1|true|1".to_owned(),
            "middle script".to_owned(),
            "inner script false|true|true|true|1|1|true|true".to_owned(),
            "inner window load".to_owned(),
            "middle iframe load|interactive|complete".to_owned(),
            "middle window load".to_owned(),
            "top iframe load|interactive|complete".to_owned(),
            "top window load".to_owned(),
            "middle".to_owned(),
            "Inner".to_owned(),
        ]
    );
}

#[test]
fn a_document_that_refuses_to_be_shown_is_not() {
    let pages = Pages::new();
    let server = pages.server(vec![
        (
            "/deny",
            Route::html_with(
                "<body><h1>Denied</h1></body>",
                &[("X-Frame-Options", "DENY".to_owned())],
            ),
        ),
        (
            "/none",
            Route::html_with(
                "<body><h1>None</h1></body>",
                &[(
                    "Content-Security-Policy",
                    "frame-ancestors 'none'".to_owned(),
                )],
            ),
        ),
        (
            "/page",
            Route::html(&format!(
                r#"<body><pre id="out"></pre>
<iframe id="deny" src="/deny"></iframe>
<iframe id="none" src="/none"></iframe>
<iframe id="self" src="/self"></iframe>
<script>
{SAY}
for (const id of ['deny', 'none', 'self']) {{
  const f = document.getElementById(id);
  f.onload = () => say(id + ' load [' + f.contentWindow.document.body.textContent + ']');
}}
</script></body>"#
            )),
        ),
        (
            "/self",
            Route::html_with(
                "<body><h1>Shown</h1></body>",
                &[(
                    "Content-Security-Policy",
                    "default-src *; frame-ancestors 'self'".to_owned(),
                )],
            ),
        ),
    ]);
    let outcome = pages.load(&server.url("/page"), 200);
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    assert_eq!(
        said(&outcome, &[&server]),
        [
            "Refused to display '<origin>/deny' in a frame because it set 'X-Frame-Options' to 'deny'.",
            "Refused to frame '<origin>/none' because an ancestor violates the following Content Security Policy directive: \"frame-ancestors 'none'\".",
        ]
    );
    // A frame that was refused says it has loaded all the same, and shows
    // nothing.
    assert_eq!(
        lines(&outcome),
        [
            "deny load []".to_owned(),
            "none load []".to_owned(),
            "self load [Shown]".to_owned(),
            "Shown".to_owned(),
        ]
    );
    assert_eq!(
        outcome.frames,
        [
            "about:blank".to_owned(),
            "about:blank".to_owned(),
            server.url("/self"),
        ]
    );
    let text = outcome.text();
    assert!(
        text.contains("Shown") && !text.contains("Denied") && !text.contains("None"),
        "{text}"
    );
}

#[test]
fn a_page_shows_at_most_so_many_frames_and_so_deep() {
    let pages = Pages::new();
    let many: String = (0..30)
        .map(|at| format!(r#"<iframe src="/child/{at}"></iframe>"#))
        .collect();
    let mut routes: Vec<(&str, Route)> = Vec::new();
    for at in 0..30 {
        routes.push((
            Box::leak(format!("/child/{at}").into_boxed_str()),
            Route::html(&format!("<body><p>child {at}</p></body>")),
        ));
    }
    routes.push((
        "/page",
        Route::html(&format!(
            r#"<body><pre id="out"></pre>{many}<script>
{SAY}
say('shown ' + window.length + ' ' + document.querySelectorAll('iframe').length);
// Every `iframe` says it has loaded, the ones left without a frame too.
let loads = 0;
for (const f of document.querySelectorAll('iframe')) f.onload = () => loads++;
setTimeout(() => say('loads ' + loads), 50);
</script></body>"#
        )),
    ));
    // A chain, each frame showing the next, six long.
    for depth in 1..=6 {
        routes.push((
            Box::leak(format!("/deep/{depth}").into_boxed_str()),
            Route::html(&format!(
                r#"<body><p>deep {depth}</p><iframe src="/deep/{}"></iframe><script>
top.say('deep {depth} ' + [window.length, location.pathname.split('/').pop()].join(' '));
</script></body>"#,
                depth + 1
            )),
        ));
    }
    routes.push((
        "/chain",
        Route::html(&format!(
            r#"<body><pre id="out"></pre><script>{SAY}</script><iframe src="/deep/1"></iframe></body>"#
        )),
    ));
    let server = pages.server(routes);

    let outcome = pages.load(&server.url("/page"), 200);
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    assert_eq!(outcome.frames.len(), 24, "{} frames", outcome.frames.len());
    let console = said(&outcome, &[&server]);
    assert_eq!(console.len(), 6, "{console:?}");
    assert!(console[0].contains("at most 24 frames"), "{console:?}");
    let text = outcome.text();
    assert!(text.contains("shown 24 30"), "{text}");
    assert!(text.contains("loads 30"), "{text}");
    assert!(
        text.contains("child 23") && !text.contains("child 24"),
        "{text}"
    );

    let deep = pages.load(&server.url("/chain"), 200);
    assert_eq!(deep.state, LoadState::Loaded, "{:?}", deep.error);
    assert_eq!(deep.frames.len(), 4, "{:?}", deep.frames);
    assert_eq!(
        lines(&deep),
        [
            "deep 1 1 1".to_owned(),
            "deep 2 1 2".to_owned(),
            "deep 3 1 3".to_owned(),
            // The frame four deep shows none, and says nothing of a fifth.
            "deep 4 0 4".to_owned(),
            "deep 1".to_owned(),
            "deep 2".to_owned(),
            "deep 3".to_owned(),
            "deep 4".to_owned(),
        ]
    );
    assert_eq!(
        said(&deep, &[&server]),
        ["Stopped: a page may nest frames at most 4 deep"]
    );
}

#[test]
fn an_iframe_a_script_makes_is_shown_while_the_page_settles() {
    let pages = Pages::new();
    let server = pages.server(vec![
        ("/late", Route::html("<body><h3>Late</h3></body>")),
        (
            "/page",
            Route::html(&page(
                "",
                r#"
setTimeout(() => {
  const f = document.createElement('iframe');
  f.src = '/late';
  f.onload = () => say('late load ' + [f.contentWindow.document.readyState,
    f.contentDocument.body.textContent.trim(), window.length, frames[0] === f.contentWindow].join('|'));
  document.body.appendChild(f);
}, 20);
"#,
            )),
        ),
    ]);
    // The page settles for long enough for the timer to fire and the
    // frame to load.
    let outcome = pages.load(&server.url("/page"), 500);
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    assert!(outcome.console.is_empty(), "{:?}", outcome.console);
    assert_eq!(outcome.frames, [server.url("/late")]);
    assert_eq!(
        lines(&outcome),
        [
            "late load complete|Late|1|true".to_owned(),
            "Late".to_owned()
        ]
    );
}

#[test]
fn a_srcdoc_frame_shows_what_it_was_given() {
    let pages = Pages::new();
    let server = pages.server(vec![(
        "/page",
        Route::html(&format!(
            r#"<body><pre id="out"></pre>
<iframe id="f" srcdoc="&lt;p&gt;Written&lt;/p&gt;&lt;script&gt;parent.say('srcdoc ' + [location.href, document.querySelector('p').textContent, parent.document.getElementById('f') === frameElement, document.baseURI].join('|'))&lt;/script&gt;"></iframe>
<script>
{SAY}
document.getElementById('f').onload = () => say('srcdoc load ' + document.getElementById('f').contentDocument.querySelector('p').textContent);
</script></body>"#
        )),
    )]);
    let outcome = pages.load(&server.url("/page"), 100);
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    assert!(outcome.console.is_empty(), "{:?}", outcome.console);
    assert_eq!(
        lines(&outcome),
        [
            format!("srcdoc about:srcdoc|Written|true|{}", server.url("/page")),
            "srcdoc load Written".to_owned(),
            "Written".to_owned(),
        ]
    );
    assert_eq!(outcome.frames, ["about:srcdoc"]);
}

#[test]
fn an_iframe_with_nothing_to_show_is_an_empty_page_of_its_parents_origin() {
    let pages = Pages::new();
    let server = pages.server(vec![(
        "/page",
        Route::html(&format!(
            r#"<body><pre id="out"></pre><iframe id="f"></iframe><script>
{SAY}
const f = document.getElementById('f');
const w = f.contentWindow;
say('empty ' + [w.document.URL, w.location.href, w.document.body.innerHTML, f.contentDocument === w.document,
  w.parent === window, w.length].join('|'));
w.document.body.innerHTML = '<b>written</b>';
f.onload = () => say('load ' + [f.contentDocument.body.textContent, window.length].join('|'));
</script></body>"#
        )),
    )]);
    let outcome = pages.load(&server.url("/page"), 100);
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    assert!(outcome.console.is_empty(), "{:?}", outcome.console);
    assert_eq!(
        lines(&outcome),
        [
            "empty about:blank|about:blank||true|true|0".to_owned(),
            "load written|1".to_owned(),
            "written".to_owned(),
        ]
    );
    assert_eq!(outcome.frames, ["about:blank"]);
}

#[test]
fn a_frame_runs_scripts_timers_and_requests_of_its_own() {
    let pages = Pages::new();
    let server = pages.server(vec![
        ("/data", Route::text("application/json", r#"{"n": 7}"#)),
        (
            "/frame.js",
            Route::script(
                r#"parent.say('frame script ' + [document.currentScript.src.endsWith('/frame.js'), window === parent.frames[0], top.document.URL].join('|'));"#,
            ),
        ),
        (
            "/child",
            Route::html(
                r#"<body><p>Frame</p><script src="/frame.js"></script><script>
const say = text => parent.say(text);
say('start ' + document.readyState);
setTimeout(async () => {
  say('timer ' + document.readyState);
  const reply = await fetch('/data');
  const data = await reply.json();
  say('fetched ' + [reply.status, data.n, reply.headers.get('content-type')].join('|'));
  const xhr = new XMLHttpRequest();
  xhr.open('GET', '/data');
  xhr.onload = () => say('xhr ' + [xhr.status, JSON.parse(xhr.responseText).n].join('|'));
  xhr.send();
}, 10);
</script></body>"#,
            ),
        ),
        (
            "/page",
            Route::html(&format!(
                r#"<body><pre id="out"></pre><iframe id="f" src="/child"></iframe><script>{SAY}</script></body>"#
            )),
        ),
    ]);
    let outcome = pages.load(&server.url("/page"), 600);
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    assert!(outcome.console.is_empty(), "{:?}", outcome.console);
    let top = server.url("/page");
    assert_eq!(
        lines(&outcome),
        [
            format!("frame script true|true|{top}"),
            "start loading".to_owned(),
            "timer complete".to_owned(),
            "fetched 200|7|application/json".to_owned(),
            "xhr 200|7".to_owned(),
            "Frame".to_owned(),
        ]
    );
}

#[test]
fn frames_are_not_shown_unless_asked_for() {
    let pages = Pages::new();
    let server = pages.server(vec![
        ("/child", Route::html("<body><h1>Child</h1></body>")),
        (
            "/page",
            Route::html(&format!(
                r#"<body><pre id="out"></pre><iframe id="f" src="/child"></iframe><script>
{SAY}
const f = document.getElementById('f');
say('unshown ' + [f.contentWindow === null, f.contentDocument === null, window.length,
  frames.length, frames[0]].join('|'));
let loads = 0;
f.onload = () => loads++;
setTimeout(() => say('loads ' + loads), 50);
</script></body>"#
            )),
        ),
    ]);
    let outcome = pages.load_with(&server.url("/page"), 200, Options::default());
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    assert!(outcome.console.is_empty(), "{:?}", outcome.console);
    assert_eq!(
        lines(&outcome),
        ["unshown true|true|0|0|".to_owned(), "loads 0".to_owned()]
    );
    assert!(outcome.frames.is_empty());
    assert!(!outcome.text().contains("Child"));
}

#[test]
fn a_frame_whose_document_did_not_come_says_so_and_has_loaded() {
    let pages = Pages::new();
    let server = pages.server(vec![
        ("/gone", Route::status(404, "gone")),
        (
            "/page",
            Route::html(&format!(
                r#"<body><pre id="out"></pre><iframe id="f" src="/gone"></iframe><iframe id="g" src="http://127.0.0.1:9/nothing"></iframe><script>
{SAY}
for (const id of ['f', 'g']) {{
  const f = document.getElementById(id);
  f.onload = () => say(id + ' load [' + f.contentWindow.document.body.textContent.trim() + ']');
}}
</script></body>"#
            )),
        ),
    ]);
    let outcome = pages.load(&server.url("/page"), 200);
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    // The frame that asked says why on its console, once each.
    let console = said(&outcome, &[&server]);
    assert_eq!(console.len(), 2, "{console:?}");
    assert_eq!(
        console[0],
        "Failed to load resource: the server responded with a status of 404"
    );
    assert!(
        console[1].starts_with("Failed to load resource: "),
        "{console:?}"
    );
    // The frame whose document did not come is still a frame, showing
    // nothing.
    assert_eq!(
        outcome.frames,
        [server.url("/gone"), "about:blank".to_owned()]
    );
    assert_eq!(
        lines(&outcome),
        [
            "f load [gone]".to_owned(),
            "g load []".to_owned(),
            // What the server said is shown as a text file is.
            "gone".to_owned(),
        ]
    );
}

#[test]
fn a_frame_goes_on_to_other_documents_and_leaves_with_its_iframe() {
    let pages = Pages::new();
    let server = pages.server(vec![
        (
            "/page",
            Route::html(&format!(
                r#"<body><pre id="out"></pre><iframe id="f" name="inner" src="/one"></iframe>
<script>
{SAY}
const f = document.getElementById('f');
let step = 0;
f.onload = () => {{
  say([f.contentWindow.location.pathname, frames.length].join('|'));
  if (++step === 2) f.src = '/three';
  if (step === 3) {{ f.remove(); say([f.contentWindow, frames.length].join('|')); }}
}};
</script></body>"#
            )),
        ),
        (
            "/one",
            Route::html(
                "<script>setTimeout(() => location.href = '/two', 5); \
                 setTimeout(() => parent.say('late'), 60)</script>",
            ),
        ),
        (
            "/two",
            Route::html(
                "<script>document.cookie = 'seen=yes'; localStorage.kept = 'here'; \
                 parent.say([document.referrer.split('/').pop(), name].join('|'))</script>",
            ),
        ),
        (
            "/three",
            Route::html(
                "<script>parent.say([document.cookie, localStorage.kept, name].join('|'))</script>",
            ),
        ),
    ]);
    let outcome = pages.load(&server.url("/page"), 200);
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    assert!(outcome.console.is_empty(), "{:?}", outcome.console);
    assert_eq!(
        lines(&outcome),
        [
            "/one|1",
            "one|inner",
            "/two|1",
            "seen=yes|here|inner",
            "/three|1",
            "|0",
        ]
    );
    // The frame has gone, and so has what it showed.
    assert!(outcome.frames.is_empty(), "{:?}", outcome.frames);
}

#[test]
fn a_frame_that_never_stops_moving_is_stopped() {
    let pages = Pages::new();
    let server = pages.server(vec![
        ("/page", Route::html(r#"<iframe src="/again"></iframe>"#)),
        ("/again", Route::html("<script>location.reload()</script>")),
    ]);
    let outcome = pages.load(&server.url("/page"), 300);
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    let said: Vec<&str> = outcome.console.iter().map(|e| &*e.text).collect();
    assert_eq!(
        said,
        ["Not followed: the frame was left for another document 10 times"]
    );
}
