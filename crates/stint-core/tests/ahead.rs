//! Scripts are asked for ahead of their turn, and run in it.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use stint_core::{LoadOutcome, Options, load};
use stint_testing::{FixtureServer, Route};

struct Net(tokio::runtime::Runtime);

impl Net {
    fn new() -> Self {
        Self(tokio::runtime::Runtime::new().unwrap())
    }
    fn server(&self, routes: Vec<(&str, Route)>) -> FixtureServer {
        self.0.block_on(FixtureServer::start(routes)).unwrap()
    }
    fn load(&self, url: &str, options: &Options) -> LoadOutcome {
        load(self.0.handle(), url, options)
    }
}

/// What a server was asked for, in order, and how many of its answers were
/// on their way at once at most.
#[derive(Clone, Default)]
struct Log {
    asked: Arc<Mutex<Vec<String>>>,
    now: Arc<AtomicUsize>,
    most: Arc<AtomicUsize>,
}

impl Log {
    /// A script that takes a while to come.
    fn script(&self, milliseconds: u64, status: u16, body: &str) -> Route {
        let (log, body) = (self.clone(), body.to_owned());
        Route::answer(move |request, _, _| {
            log.asked.lock().unwrap().push(request.to_owned());
            let now = log.now.fetch_add(1, Ordering::SeqCst) + 1;
            log.most.fetch_max(now, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(milliseconds));
            log.now.fetch_sub(1, Ordering::SeqCst);
            (status, body.clone())
        })
        .typed("text/javascript")
    }
    /// A script that comes once this many are on their way at once, or after
    /// ten seconds without.
    fn meeting(&self, others: usize, body: &str) -> Route {
        let (log, body) = (self.clone(), body.to_owned());
        Route::answer(move |request, _, _| {
            log.asked.lock().unwrap().push(request.to_owned());
            let now = log.now.fetch_add(1, Ordering::SeqCst) + 1;
            log.most.fetch_max(now, Ordering::SeqCst);
            let started = Instant::now();
            while log.most() < others && started.elapsed() < Duration::from_secs(10) {
                std::thread::sleep(Duration::from_millis(1));
            }
            log.now.fetch_sub(1, Ordering::SeqCst);
            (200, body.clone())
        })
        .typed("text/javascript")
    }
    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
    fn most(&self) -> usize {
        self.most.load(Ordering::SeqCst)
    }
}

fn said(outcome: &LoadOutcome) -> Vec<&str> {
    let console = outcome.console.iter();
    console.map(|entry| entry.text.as_str()).collect()
}

#[test]
fn scripts_come_side_by_side_and_run_in_order() {
    let (net, log) = (Net::new(), Log::default());
    let server = net.server(vec![
        (
            "/",
            Route::html(
                "<script src=/a.js></script><script src=/b.js></script>
                 <script>console.log('inline')</script>
                 <script src=/c.js></script><script src=/a.js></script>",
            ),
        ),
        // None comes before all are asked for.
        ("/a.js", log.meeting(3, "console.log('a')")),
        ("/b.js", log.meeting(3, "console.log('b')")),
        ("/c.js", log.meeting(3, "console.log('c')")),
    ]);
    let outcome = net.load(&server.url("/"), &Options::default());
    assert_eq!(said(&outcome), ["a", "b", "inline", "c", "a"]);
    assert_eq!(log.most(), 3, "{:?}", log.asked());
}

#[test]
fn what_a_module_imports_comes_side_by_side_and_once() {
    let (net, log) = (Net::new(), Log::default());
    let server = net.server(vec![
        (
            "/",
            Route::html("<script type=module src=/main.js></script>"),
        ),
        (
            "/main.js",
            log.script(
                0,
                200,
                "import '/one.js'; import '/two.js'; console.log('main')",
            ),
        ),
        (
            "/one.js",
            log.meeting(2, "import '/shared.js'; console.log('one')"),
        ),
        (
            "/two.js",
            log.meeting(2, "import '/shared.js'; console.log('two')"),
        ),
        ("/shared.js", log.script(0, 200, "console.log('shared')")),
    ]);
    let outcome = net.load(&server.url("/"), &Options::default());
    assert_eq!(said(&outcome), ["shared", "one", "two", "main"]);
    assert_eq!(log.most(), 2, "{:?}", log.asked());
    let mut asked = log.asked();
    asked.sort();
    assert_eq!(
        asked,
        [
            "GET /main.js",
            "GET /one.js",
            "GET /shared.js",
            "GET /two.js"
        ]
    );
}

#[test]
fn a_page_goes_on_while_what_it_inserts_is_on_its_way() {
    let (net, log) = (Net::new(), Log::default());
    let server = net.server(vec![
        (
            "/",
            Route::html(
                "<body><script>
                 const add = (src, async) => {
                   const script = document.createElement('script');
                   if (async !== undefined) script.async = async;
                   script.src = src;
                   script.onload = () => console.log('loaded ' + src);
                   document.body.append(script);
                   return script.async;
                 };
                 addEventListener('load', () => setTimeout(() => {
                   console.log(add('/slow.js'), add('/first.js', false), add('/second.js', false));
                   add('/quick.js');
                   setTimeout(() => console.log('timer'), 100);
                 }));
                 </script>",
            ),
        ),
        ("/slow.js", log.script(900, 200, "console.log('slow')")),
        ("/first.js", log.script(500, 200, "console.log('first')")),
        ("/second.js", log.script(0, 200, "console.log('second')")),
        ("/quick.js", log.script(0, 200, "console.log('quick')")),
    ]);
    // The settle time is over long before the last of them comes.
    let options = Options {
        settle: Duration::from_millis(200),
        ..Options::default()
    };
    let outcome = net.load(&server.url("/"), &options);
    assert_eq!(
        said(&outcome),
        [
            "true false false",
            "quick",
            "loaded /quick.js",
            "timer",
            "first",
            "loaded /first.js",
            "second",
            "loaded /second.js",
            "slow",
            "loaded /slow.js",
        ]
    );
}

#[test]
fn a_crawler_that_takes_its_time_asks_for_one_at_a_time() {
    let routes = |log: &Log| {
        vec![
            (
                "/",
                Route::html("<script src=/a.js></script><script src=/b.js></script>"),
            ),
            ("/a.js", log.script(100, 200, "console.log('a')")),
            ("/b.js", log.script(100, 200, "console.log('b')")),
        ]
    };
    let mut limited = Options::default();
    limited.network.rate_limit = Some(Duration::from_millis(1));
    let mut polite = Options::default();
    polite.network.robots = true;
    for options in [limited, polite] {
        let (net, log) = (Net::new(), Log::default());
        let server = net.server(routes(&log));
        let outcome = net.load(&server.url("/"), &options);
        assert_eq!(said(&outcome), ["a", "b"]);
        assert_eq!(log.most(), 1);
    }
}

#[test]
fn a_script_that_does_not_come_is_reported_in_its_turn() {
    let (net, log) = (Net::new(), Log::default());
    let server = net.server(vec![
        (
            "/",
            Route::html(
                "<script src=/a.js></script>
                 <script src=/gone.js onerror=\"console.log('no gone')\"></script>
                 <script src=/blocked.js onerror=\"console.log('no blocked')\"></script>
                 <script src=/b.js></script>",
            ),
        ),
        ("/a.js", log.script(150, 200, "console.log('a')")),
        ("/gone.js", log.script(0, 404, "console.log('never')")),
        ("/blocked.js", log.script(0, 200, "console.log('never')")),
        ("/b.js", log.script(0, 200, "console.log('b')")),
    ]);
    let mut options = Options::default();
    options.network.blocked = vec!["*/blocked.js".into()];
    let outcome = net.load(&server.url("/"), &options);
    let said = said(&outcome);
    let of_the_page = ["a", "no gone", "no blocked", "b"];
    let heard: Vec<_> = said
        .iter()
        .filter(|text| of_the_page.contains(text))
        .collect();
    assert_eq!(heard, of_the_page.iter().collect::<Vec<_>>(), "{said:?}");
    // Each failure is told of once.
    for (name, why) in [("/gone.js", "404"), ("/blocked.js", "is blocked by")] {
        let told = said.iter().filter(|text| text.contains(why)).count();
        assert_eq!(told, 1, "{name}: {said:?}");
        let asked = log.asked().iter().filter(|url| url.contains(name)).count();
        assert_eq!(asked, usize::from(name == "/gone.js"), "{name}");
    }
}

#[test]
fn a_script_in_a_comment_or_a_template_is_not_asked_for() {
    let (net, log) = (Net::new(), Log::default());
    let server = net.server(vec![
        (
            "/",
            Route::html(
                "<!-- <script src=/x.js></script> -->
                 <template><script src=/x.js></script></template>
                 <script type=text/plain src=/x.js></script>
                 <script>const markup = '<script src=/x.js>';</script>
                 <script src=/a.js></script>",
            ),
        ),
        ("/a.js", log.script(0, 200, "console.log('a')")),
        ("/x.js", log.script(0, 200, "console.log('x')")),
    ]);
    let outcome = net.load(&server.url("/"), &Options::default());
    assert_eq!(said(&outcome), ["a"]);
    assert_eq!(log.asked(), ["GET /a.js"]);
}
