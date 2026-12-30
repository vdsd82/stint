//! Service workers end to end: a page registers one, it takes the page's
//! requests, and it is there for the next page of the session.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use stint_core::{Budget, LoadOutcome, LoadState, Options, load};
use stint_testing::{FixtureServer, Route};

struct Pages {
    runtime: tokio::runtime::Runtime,
    /// One session's: its loads share the service workers.
    options: Options,
}

impl Pages {
    fn new() -> Self {
        Self {
            runtime: tokio::runtime::Runtime::new().expect("a runtime"),
            options: Options {
                storage: Some(Default::default()),
                ..Options::default()
            },
        }
    }

    fn server(&self, routes: Vec<(&str, Route)>) -> FixtureServer {
        self.runtime
            .block_on(FixtureServer::start(routes))
            .expect("the fixture server")
    }

    fn load(&self, url: &str) -> LoadOutcome {
        load(self.runtime.handle(), url, &self.options)
    }

    /// The lines a page wrote, once it has loaded as it should.
    fn lines(&self, url: &str) -> Vec<String> {
        let outcome = self.load(url);
        assert_eq!(
            outcome.state,
            LoadState::Loaded,
            "{:?} {:?}",
            outcome.error,
            outcome.console
        );
        let lines: Vec<String> = outcome.text().lines().map(str::to_owned).collect();
        assert!(!lines.is_empty(), "{:?}", outcome.console);
        lines
    }
}

/// A page whose script writes a line with `say`, and whatever stops it.
fn page(script: &str) -> Route {
    Route::html(&format!(
        r#"<body><pre id="out"></pre><script>
const say = (...text) => {{ document.getElementById('out').textContent += text.join(' ') + '\n'; }};
const get = async (url, init) => {{ const r = await fetch(url, init); return r.status + ' ' + await r.text(); }};
const xhr = (url, wait = true) => new Promise(done => {{
  const r = new XMLHttpRequest();
  r.open('GET', url, wait);
  r.onloadend = () => done(r.status + ' ' + r.responseText);
  r.send();
}});
const sw = navigator.serviceWorker;
(async () => {{ {script} }})().catch(error => say('threw ' + error.name + ': ' + error.message));
</script></body>"#
    ))
}

/// Takes over at once, and answers with what it was asked.
const EAGER: &str = "
oninstall = event => event.waitUntil(skipWaiting());
onactivate = event => event.waitUntil(clients.claim());
";

/// Resolves once a worker controls the page.
const CONTROLLED: &str = "
await sw.register('/sw.js');
if (!sw.controller) await new Promise(done => { sw.oncontrollerchange = done; });
";

/// The page of the to-do: the API takes each token once, and only the worker
/// knows where to get the next.
#[test]
fn a_worker_that_rotates_tokens_keeps_a_page_signed_in() {
    let pages = Pages::new();
    let valid = Arc::new(Mutex::new((0, String::new())));
    let issued = Arc::clone(&valid);
    let server = pages.server(vec![
        (
            "/",
            page(&format!(
                "say('before', await get('/api/a'));
                 {CONTROLLED}
                 for (const at of ['b', 'c']) say(await get('/api/' + at));
                 say('xhr', await xhr('/api/d'));
                 say('sync', await xhr('/api/e', false));"
            )),
        ),
        ("/next", page("say(!!sw.controller, await get('/api/f'));")),
        (
            "/sw.js",
            Route::script(&format!(
                "{EAGER}
let token = null;
const renew = async () => {{
  const answer = await fetch('/token', {{method: 'POST', body: token ?? 'first'}});
  token = await answer.text();
}};
const signed = request => fetch(new Request(request, {{headers: {{authorization: 'Bearer ' + token}}}}));
onfetch = event => {{
  if (!new URL(event.request.url).pathname.startsWith('/api/')) return;
  event.respondWith((async () => {{
    if (!token) await renew();
    const answer = await signed(event.request);
    if (answer.status !== 401) return answer;
    await renew();
    return signed(event.request);
  }})());
}};"
            )),
        ),
        (
            "/token",
            Route::answer(move |line, _, before| {
                let mut token = issued.lock().unwrap();
                assert_eq!(line, "POST /token");
                assert!(before == "first" && token.0 == 0 || before == token.1);
                token.0 += 1;
                token.1 = format!("t{}", token.0);
                (200, token.1.clone())
            }),
        ),
    ]
    .into_iter()
    .chain(["a", "b", "c", "d", "e", "f"].map(|name| {
        let valid = Arc::clone(&valid);
        let path: &'static str = Box::leak(format!("/api/{name}").into_boxed_str());
        // Each token is good for two calls.
        let route = Route::answer(move |line, headers, _| {
            static USED: Mutex<Vec<String>> = Mutex::new(Vec::new());
            let token = valid.lock().unwrap().1.clone();
            let mut used = USED.lock().unwrap();
            let sent = headers.iter().find(|(name, _)| name == "authorization");
            if token.is_empty()
                || sent.is_none_or(|(_, value)| *value != format!("Bearer {token}"))
                || used.iter().filter(|one| **one == token).count() >= 2
            {
                return (401, "who are you".to_owned());
            }
            used.push(token.clone());
            (200, format!("{line} with {token}"))
        });
        (path, route)
    }))
    .collect());
    assert_eq!(
        pages.lines(&server.url("/")),
        [
            "before 401 who are you",
            "200 GET /api/b with t1",
            "200 GET /api/c with t1",
            "xhr 200 GET /api/d with t2",
            "sync 200 GET /api/e with t2",
        ]
    );
    // The next page of the session is served from its first request on, by
    // the worker that still has the token.
    assert_eq!(
        pages.lines(&server.url("/next")),
        ["true 200 GET /api/f with t3"]
    );
}

#[test]
fn a_worker_goes_through_its_stages_as_its_page_hears() {
    let pages = Pages::new();
    let server = pages.server(vec![
        (
            "/app/",
            page(
                "const first = await sw.getRegistration();
say(first, sw.controller, sw instanceof ServiceWorkerContainer, 'serviceWorker' in navigator);
sw.ready.then(r => say('ready', r.active.state, r === registration));
sw.oncontrollerchange = () => say('controller', sw.controller.state);
const registration = await sw.register('sw.js');
say(new URL(registration.scope).pathname, registration.installing.state, registration.active);
registration.onupdatefound = () => say('found');
const worker = registration.installing;
worker.onstatechange = () => say(worker.state, registration.active === worker, registration.waiting === worker);
await new Promise(done => worker.addEventListener('statechange', () => worker.state === 'activated' && done()));
say(await registration === await sw.getRegistration(), (await sw.getRegistrations()).length);
say(await sw.register('sw.js') === registration);",
            ),
        ),
        ("/app/sw.js", Route::script("oninstall = e => e.waitUntil(new Promise(done => setTimeout(done, 20)));")),
        (
            "/app/again",
            page(
                "say(sw.controller?.state, new URL(sw.controller.scriptURL).pathname, (await sw.ready).active === sw.controller);
const registration = await sw.getRegistration();
say(await registration.unregister(), await registration.unregister(), await sw.getRegistration());",
            ),
        ),
        ("/app/last", page("say(sw.controller, await sw.getRegistration());")),
        ("/", page("say(sw.controller);")),
    ]);
    assert_eq!(
        pages.lines(&server.url("/app/")),
        [
            "  true true",
            "/app/ installing ",
            "found",
            "installed false true",
            "activating true false",
            "ready activating true",
            "activated true false",
            "true 1",
            "true",
        ]
    );
    assert_eq!(
        pages.lines(&server.url("/app/again")),
        ["activated /app/sw.js true", "true false "]
    );
    assert_eq!(pages.lines(&server.url("/app/last")), [" "]);
}

#[test]
fn a_new_worker_waits_for_the_pages_of_the_old_one_unless_it_skips() {
    let pages = Pages::new();
    let sw = |more: &str| {
        Route::script(&format!(
            "onfetch = e => e.respondWith(new Response(location.pathname)); {more}"
        ))
    };
    let server = pages.server(vec![
        ("/one", page("await sw.register('/1.js'); await sw.ready;")),
        (
            "/two",
            page(
                "const r = await sw.register('/2.js', {scope: '/'});
const worker = r.installing;
await new Promise(done => { worker.onstatechange = done; });
say(worker.state, r.waiting === worker, await get('/x'));",
            ),
        ),
        (
            "/three",
            page(
                "say(await get('/x'));
const before = sw.controller;
const changed = new Promise(done => { sw.oncontrollerchange = done; });
await sw.register('/3.js', {scope: '/'});
await changed;
say(await get('/x'), before.state);",
            ),
        ),
        ("/1.js", sw("")),
        ("/2.js", sw("")),
        ("/3.js", sw("skipWaiting();")),
    ]);
    pages.load(&server.url("/one"));
    assert_eq!(
        pages.lines(&server.url("/two")),
        ["installed true 200 /1.js"]
    );
    assert_eq!(
        pages.lines(&server.url("/three")),
        ["200 /2.js", "200 /3.js redundant"]
    );
}

#[test]
fn a_registration_that_may_not_be_is_refused_as_a_browser_refuses_it() {
    let pages = Pages::new();
    let server = pages.server(vec![
        (
            "/",
            page(
                "const ask = (...rest) => sw.register(...rest).then(() => 'registered', e => e.name + ' ' + (e.message.split('): ')[1] ?? ''));
say(await ask('/gone.js'));
say(await ask('/page.html'));
say(await ask('/throws.js'));
say(await ask('/moved.js'));
say(await ask('https://other.test/sw.js'));
say(await ask('/deep/sw.js', {scope: '/'}));
say(await ask('/allowed/sw.js', {scope: '/'}));
say(await ask('data:text/javascript,1'));",
            ),
        ),
        ("/page.html", Route::html("")),
        ("/throws.js", Route::script("throw new Error('no')")),
        (
            "/moved.js",
            Route::Redirect {
                location: "/deep/sw.js".into(),
                status: 302,
            },
        ),
        ("/deep/sw.js", Route::script("")),
        (
            "/allowed/sw.js",
            Route::With {
                content_type: "text/javascript",
                body: Vec::new(),
                headers: vec![("Service-Worker-Allowed", "/".into())],
            },
        ),
    ]);
    let lines = pages.lines(&server.url("/"));
    let starts = [
        "TypeError A bad HTTP response code (404)",
        "SecurityError The script has an unsupported MIME type ('text/html')",
        "TypeError ServiceWorker script evaluation failed",
        "TypeError The script resource is behind a redirect",
        "SecurityError",
        "SecurityError The path of the provided scope ('/') is not under",
        "registered",
        "TypeError",
    ];
    assert_eq!(lines.len(), starts.len(), "{lines:#?}");
    for (line, start) in lines.iter().zip(starts) {
        assert!(line.starts_with(start), "{line:?} is not {start:?}");
    }
}

#[test]
fn what_a_worker_answers_is_what_the_page_reads() {
    let pages = Pages::new();
    let other = pages.server(vec![("/open", Route::text("text/plain", "not for you"))]);
    let server = pages.server(vec![
        (
            "/",
            page(&format!(
                "{CONTROLLED}
const other = '{}/open';
const failed = promise => promise.then(() => 'answered', e => e.name);
const made = await fetch('/made', {{method: 'PUT', body: 'x=1', headers: {{'X-One': '1'}}}});
say(made.status, made.headers.get('x-two'), new URL(made.url).pathname, await made.text());
say(await get('/network'), '|', await get('/later'));
say(await failed(fetch('/rejects')), await failed(fetch('/nothing')), await failed(fetch('/error')));
say(await failed(fetch(other)), await failed(fetch('/opaque')), (await fetch(other, {{mode: 'no-cors'}})).type);
const parts = [];
for (const r = (await fetch('/stream')).body.getReader();;) {{
  const {{value, done}} = await r.read();
  if (done) break;
  parts.push(new TextDecoder().decode(value));
}}
say(parts);
say((await fetch('/json').then(r => r.json())).ok, (await (await fetch('/blob')).blob()).type);",
                other.base()
            )),
        ),
        ("/network", Route::text("text/plain", "from the server")),
        ("/later", Route::text("text/plain", "from the server")),
        (
            "/sw.js",
            Route::script(&format!(
                "{EAGER}
const answers = {{
  '/made': async ({{request: r}}) => new Response([r.method, r.headers.get('x-one'), await r.text()].join(), {{status: 201, headers: {{'X-Two': '2'}}}}),
  '/later': async e => {{ await new Promise(done => setTimeout(done, 10)); return fetch(e.request); }},
  '/rejects': async () => {{ throw new Error('no'); }},
  '/nothing': async () => undefined,
  '/error': async () => Response.error(),
  '/opaque': () => fetch('{}/open', {{mode: 'no-cors'}}),
  '/stream': async () => new Response(new ReadableStream({{async start(c) {{
    for (const part of ['a', 'b']) {{ c.enqueue(new TextEncoder().encode(part)); await new Promise(done => setTimeout(done, 5)); }}
    c.close();
  }}}})),
  '/json': async () => Response.json({{ok: 'yes'}}),
  '/blob': async () => new Response(new Blob(['<p>'], {{type: 'text/html'}})),
}};
onfetch = e => {{ const answer = answers[new URL(e.request.url).pathname]; if (answer) e.respondWith(answer(e)); }};",
                other.base()
            )),
        ),
    ]);
    assert_eq!(
        pages.lines(&server.url("/")),
        [
            "201 2 /made PUT,1,x=1",
            "200 from the server | 200 from the server",
            "TypeError TypeError TypeError",
            "TypeError TypeError opaque",
            "a,b",
            "yes text/html",
        ]
    );
}

#[test]
fn a_page_and_its_worker_post_to_each_other() {
    let pages = Pages::new();
    let server = pages.server(vec![
        (
            "/",
            page(&format!(
                "const heard = new Promise(done => {{ sw.onmessage = done; }});
{CONTROLLED}
sw.controller.postMessage({{token: new Uint8Array([1, 2])}});
const {{data, source, origin}} = await heard;
say(JSON.stringify(data), source === sw.controller, origin === location.origin);
try {{ sw.controller.postMessage(() => 1); }} catch (e) {{ say(e.name); }}"
            )),
        ),
        (
            "/sw.js",
            Route::script(&format!(
                "{EAGER}
let count = 0;
onmessage = event => event.waitUntil((async () => {{
  count++;
  const all = await clients.matchAll();
  const same = await clients.get(event.source.id);
  all[0].postMessage([[...event.data.token], all.length, new URL(same.url).pathname, same.frameType,
    self instanceof ServiceWorkerGlobalScope, typeof document, typeof XMLHttpRequest, typeof postMessage,
    registration.active.state, count, serviceWorker === registration.active]);
}})());"
            )),
        ),
    ]);
    assert_eq!(
        pages.lines(&server.url("/")),
        [
            r#"[[1,2],1,"/","top-level",true,"undefined","undefined","undefined","activated",1,true] true true"#,
            "DataCloneError",
        ]
    );
}

#[test]
fn a_worker_is_held_to_the_limits_of_a_load() {
    let mut pages = Pages::new();
    pages.options.budget = Budget {
        script_time: Duration::from_millis(150),
        timeout: Duration::from_secs(5),
        ..Budget::default()
    };
    let server = pages.server(vec![
        (
            "/",
            page(&format!(
                "{CONTROLLED}
say(await fetch('/spin').then(() => 'answered', e => e.name), await get('/fine'));
say(await fetch('/inside').then(r => r.text()));"
            )),
        ),
        (
            "/sw.js",
            Route::script(&format!(
                "{EAGER}
onfetch = e => {{
  const {{pathname}} = new URL(e.request.url);
  if (pathname === '/spin') for (;;) {{}}
  if (pathname === '/fine') e.respondWith(new Response('fine'));
  if (pathname === '/inside') e.respondWith(fetch('http://user:pass@127.0.0.1/').catch(e => new Response(e.name + ' ' + e.message)));
}};"
            )),
        ),
        ("/hangs", page("sw.ready; await sw.register('/never.js');")),
        ("/never.js", Route::script("oninstall = e => e.waitUntil(new Promise(() => {}));")),
        ("/busy", page("await sw.register('/busy.js'); say('on');")),
        ("/busy.js", Route::script("onmessage = null; setInterval(() => {}, 1);")),
    ]);
    assert_eq!(
        pages.lines(&server.url("/")),
        [
            "TypeError 200 fine",
            "TypeError Request URLs cannot include credentials",
        ]
    );
    // A worker that never finishes installing holds up only a page that
    // waits for it, and that for no longer than a load may take.
    pages.options.service_workers = Some(Default::default());
    pages.options.budget.timeout = Duration::from_millis(700);
    let began = Instant::now();
    let outcome = pages.load(&server.url("/hangs"));
    assert_eq!(outcome.state, LoadState::ScriptLimit);
    // One with timers of its own holds up nobody.
    pages.options.service_workers = Some(Default::default());
    pages.options.budget.timeout = Duration::from_secs(20);
    assert_eq!(pages.lines(&server.url("/busy")), ["on"]);
    pages.options.service_workers = None;
    assert!(began.elapsed() < Duration::from_secs(5));
}

#[test]
fn pages_without_service_workers_see_none() {
    let mut pages = Pages::new();
    let server = pages.server(vec![(
        "/",
        page("say('serviceWorker' in navigator, typeof sw);"),
    )]);
    assert_eq!(pages.lines(&server.url("/")), ["true object"]);
    pages.options.service_workers = None;
    assert_eq!(pages.lines(&server.url("/")), ["false undefined"]);
    pages.options.service_workers = Some(Default::default());
    pages.options.workers = false;
    assert_eq!(pages.lines(&server.url("/")), ["false undefined"]);
}

#[test]
fn a_frame_is_served_as_a_page_is() {
    let mut pages = Pages::new();
    pages.options.frames = true;
    let server = pages.server(vec![
        ("/", page(CONTROLLED)),
        (
            "/holds",
            Route::html("<iframe src=/framed></iframe><script>1</script>"),
        ),
        ("/framed", page("say(await get('/x'));")),
        (
            "/sw.js",
            Route::script(&format!(
                "{EAGER} onfetch = e => e.respondWith(clients.get(e.clientId).then(c => new Response(c.frameType)));"
            )),
        ),
    ]);
    pages.load(&server.url("/"));
    assert_eq!(pages.lines(&server.url("/holds")), ["200 nested"]);
}

#[test]
fn an_update_installs_a_script_only_when_it_has_changed() {
    let pages = Pages::new();
    let asked = Mutex::new(0);
    let server = pages.server(vec![
        (
            "/",
            page(&format!(
                "{CONTROLLED}
const r = await sw.getRegistration();
say(await get('/x'), (await r.update()) === r, await get('/x'));
const changed = new Promise(done => {{ sw.oncontrollerchange = done; }});
await r.update();
await changed;
say(await get('/x'));"
            )),
        ),
        (
            "/sw.js",
            Route::answer(move |_, headers, _| {
                assert!(headers.contains(&("service-worker".into(), "script".into())));
                let mut asked = asked.lock().unwrap();
                *asked += 1;
                let version = *asked / 3;
                (
                    200,
                    format!("{EAGER} onfetch = e => e.respondWith(new Response('v{version}'));"),
                )
            })
            .typed("text/javascript"),
        ),
    ]);
    assert_eq!(
        pages.lines(&server.url("/")),
        ["200 v0 true 200 v0", "200 v1"]
    );
}

#[test]
fn a_cache_keeps_what_a_browser_keeps() {
    let pages = Pages::new();
    let server = pages.server(vec![("/", page(include_str!("caches.js")))]);
    assert_eq!(
        pages.lines(&server.url("/")),
        [
            "true [object CacheStorage] TypeError",
            "true true false",
            "201 Made 1 default first",
            "201 first | nothing | 201 first",
            "/b /a?x=1 | 200 second | 2",
            "TypeError nothing 200 b",
            "200 bonjour nothing 200 hello 2 en,fr",
            "TypeError TypeError TypeError TypeError TypeError gave undefined",
            "true  true false",
            "0,255,10,13",
            "one,two 200 b 200 two 200 from two nothing",
            "true false 200 b nothing 0",
        ]
    );
}

/// What Workbox does: everything put by in `install`, old caches dropped in
/// `activate`, and requests answered from the cache first.
#[test]
fn a_worker_that_fills_a_cache_installs_and_answers_from_it() {
    let pages = Pages::new();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let counted = |text: &'static str| {
        let asked = Arc::clone(&asked);
        Route::answer(move |line, _, _| {
            asked.lock().unwrap().push(line.to_owned());
            (200, text.to_owned())
        })
    };
    let server = pages.server(vec![
        (
            "/",
            page(&format!(
                "await (await caches.open('v0')).put('/old', new Response('old'));
{CONTROLLED}
say(await get('/a'), await get('/b'), await get('/a'), await get('/c'), await get('/c'));
say(await caches.keys(), await caches.match('/old'));"
            )),
        ),
        (
            "/next",
            page("say(await get('/a'), await get('/c'), await caches.match('/b').then(r => r.text()));"),
        ),
        ("/a", counted("a")),
        ("/b", counted("b")),
        ("/c", counted("c")),
        (
            "/sw.js",
            Route::script(
                "oninstall = e => e.waitUntil(caches.open('v1').then(c => c.addAll(['/a', '/b'])).then(skipWaiting));
onactivate = e => e.waitUntil((async () => {
  for (const name of await caches.keys()) if (name !== 'v1') await caches.delete(name);
  await clients.claim();
})());
onfetch = e => e.respondWith((async () => {
  const kept = await caches.match(e.request);
  if (kept) return kept;
  const answer = await fetch(e.request);
  const cache = await caches.open('v1');
  e.waitUntil(cache.put(e.request, answer.clone()));
  return answer;
})());",
            ),
        ),
    ]);
    assert_eq!(
        pages.lines(&server.url("/")),
        ["200 a 200 b 200 a 200 c 200 c", "v1 "]
    );
    assert_eq!(pages.lines(&server.url("/next")), ["200 a 200 c b"]);
    let mut asked = asked.lock().unwrap().clone();
    asked.sort();
    assert_eq!(asked, ["GET /a", "GET /b", "GET /c"]);
    // Another session has none of it.
    let other = Pages::new();
    assert_eq!(
        other.lines(&server.url("/next")),
        ["threw TypeError: Cannot read properties of undefined (reading 'text')"]
    );
}

#[test]
fn add_all_keeps_every_answer_or_none() {
    let pages = Pages::new();
    let other = pages.server(vec![("/open", Route::text("text/plain", "not for you"))]);
    let server = pages.server(vec![
        (
            "/",
            page(&format!(
                "const cache = await caches.open('one');
const name = promise => promise.then(value => 'gave ' + value, error => error.name);
say(await name(cache.addAll(['/a', '/gone'])), (await cache.keys()).length);
say(await name(cache.addAll(['/a', '/a'])), (await cache.keys()).length);
say(await name(cache.add(new Request('/a', {{method: 'POST'}}))), await name(cache.add('{0}/open')));
say(await name(cache.add(new Request('{0}/open', {{mode: 'no-cors'}}))), (await cache.keys()).length);
await cache.put('{0}/open', await fetch('{0}/open', {{mode: 'no-cors'}}));
const opaque = await cache.match('{0}/open');
say(opaque.type, opaque.status, await opaque.text() === '');
window.fetch = () => {{ throw new Error('not this one'); }};
say(await name(cache.addAll(['/a', '/b'])), (await cache.keys()).length);
const worker = new Worker('/worker.js');
say(await new Promise(done => {{ worker.onmessage = e => done(e.data); }}));",
                other.base()
            )),
        ),
        ("/a", Route::text("text/plain", "a")),
        ("/b", Route::text("text/plain", "b")),
        (
            "/worker.js",
            Route::script("caches.match('/b').then(r => r.text()).then(postMessage);"),
        ),
    ]);
    assert_eq!(
        pages.lines(&server.url("/")),
        [
            "TypeError 0",
            "InvalidStateError 0",
            "TypeError TypeError",
            "TypeError 0",
            "opaque 0 true",
            "gave undefined 3",
            "b",
        ]
    );
}

/// As with a site of hundreds of files to put by: the page is done long
/// before they are.
#[test]
fn a_long_install_holds_up_no_page_and_goes_on_in_the_next() {
    let mut pages = Pages::new();
    let server = pages.server(vec![
        (
            "/",
            page(
                "sw.ready.then(() => say('ready')); await sw.register('/sw.js'); say('registered');",
            ),
        ),
        (
            "/next",
            page("await sw.ready; say(await caches.match('/slow').then(r => r.text()));"),
        ),
        (
            "/slow",
            Route::answer(|_, _, _| {
                std::thread::sleep(Duration::from_secs(4));
                (200, "at last".to_owned())
            }),
        ),
        (
            "/sw.js",
            Route::script(
                "oninstall = e => e.waitUntil(caches.open('all').then(cache => cache.add('/slow')));",
            ),
        ),
    ]);
    let began = Instant::now();
    assert_eq!(pages.lines(&server.url("/")), ["registered"]);
    assert!(began.elapsed() < Duration::from_secs(4));
    pages.options.settle = Duration::from_secs(20);
    assert_eq!(pages.lines(&server.url("/next")), ["at last"]);
    // The settle time is a limit: the load was over once the worker was.
    assert!(began.elapsed() < Duration::from_secs(12));
}

#[test]
fn a_worker_the_page_has_not_looked_at_yet_is_as_far_as_it_has_got() {
    let mut pages = Pages::new();
    let server = pages.server(vec![
        (
            "/",
            page(
                "const r = await sw.register('/sw.js');
await new Promise(done => setTimeout(done, 300));
say(r.active.state, (await sw.ready) === r);",
            ),
        ),
        ("/sw.js", Route::script("oninstall = () => {};")),
    ]);
    pages.options.settle = Duration::from_secs(10);
    assert_eq!(pages.lines(&server.url("/")), ["activated true"]);
}
