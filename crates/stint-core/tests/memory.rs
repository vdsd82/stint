//! What a page may hold, wherever it holds it, and how many workers it runs.

use std::time::{Duration, Instant};

use stint_core::{Budget, LoadOutcome, LoadState, Options, load};
use stint_testing::{FixtureServer, Route};

/// As the command line has it: what Stint holds for a page counts.
#[global_allocator]
static ALLOCATOR: stint_js::Counting = stint_js::Counting;

const WHY: &str = "Stopped: a script used more memory than a page may";

fn load_with(routes: Vec<(&str, Route)>, megabytes: usize, timeout: u64) -> LoadOutcome {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let server = runtime.block_on(FixtureServer::start(routes)).unwrap();
    let options = Options::default().with_budget(Budget {
        max_memory: megabytes << 20,
        timeout: Duration::from_secs(timeout),
        // Slow machines are to reach the limit too.
        script_time: Duration::from_secs(timeout),
        ..Budget::default()
    });
    load(runtime.handle(), &server.url("/"), &options)
}

fn said(outcome: &LoadOutcome) -> Vec<&str> {
    let console = outcome.console.iter();
    console.map(|entry| entry.text.as_str()).collect()
}

fn page(script: &str) -> Vec<(&'static str, Route)> {
    let html = format!("<p>before</p><script>{script}</script><p>after</p>");
    vec![("/", Route::html(&html))]
}

#[test]
fn a_page_is_held_to_its_memory_wherever_it_puts_things() {
    for script in [
        "const a = []; for (;;) a.push(new Array(1e5).fill({}))",
        "const a = []; for (;;) a.push(1.5)",
        "for (;;) document.body.append('x'.repeat(1e6))",
        "for (;;) document.body.append(document.createElement('i'))",
        "const a = []; for (;;) a.push(new Blob(['x'.repeat(1e6)]))",
        "const a = []; for (;;) {
           const memory = new WebAssembly.Memory({initial: 160});
           new Uint8Array(memory.buffer).fill(1);
           a.push(memory);
         }",
    ] {
        let outcome = load_with(page(script), 128, 120);
        assert_eq!(outcome.state, LoadState::ScriptLimit, "{script}");
        assert_eq!(said(&outcome), [WHY], "{script}");
        let text = outcome.text();
        assert!(
            text.contains("before") && text.contains("after"),
            "{script}"
        );
    }
}

#[test]
fn a_page_that_lets_go_of_what_it_made_is_left_alone() {
    let outcome = load_with(
        page(
            "for (let i = 0; i < 400; i++) {
               new Array(1e5).fill({});
               const memory = new WebAssembly.Memory({initial: 160});
               new Uint8Array(memory.buffer).fill(1);
             }
             document.querySelector('p').textContent = 'done';",
        ),
        128,
        30,
    );
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    assert!(outcome.text().contains("done"));
}

#[test]
fn a_worker_stopped_for_its_memory_is_told_of_on_the_console() {
    let mut routes = page("new Worker('/w.js').onerror = () => console.log('heard')");
    let greedy = "const a = []; for (;;) a.push(new Array(1e5).fill({}))";
    routes.push(("/w.js", Route::script(greedy)));
    let outcome = load_with(routes, 256, 30);
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    let said = said(&outcome);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        said[0].starts_with("Stopped a worker: it used more memory than one may"),
        "{said:?}"
    );
}

#[test]
fn more_workers_than_run_at_once_take_turns() {
    let mut routes = page(
        "let done = 0;
         for (let i = 0; i < 40; i++) {
           const worker = new Worker('/w.js');
           worker.postMessage(i);
           worker.onmessage = () => {
             worker.terminate();
             if (++done === 40) console.log('all 40');
           };
         }",
    );
    routes.push((
        "/w.js",
        Route::script("onmessage = event => postMessage(event.data)"),
    ));
    let outcome = load_with(routes, 1024, 30);
    assert_eq!(said(&outcome), ["all 40"]);
}

#[test]
fn workers_that_never_get_a_turn_do_not_hold_the_load() {
    let mut routes = page("for (let i = 0; i < 40; i++) new Worker('/w.js')");
    routes.push(("/w.js", Route::script("onmessage = () => {}")));
    let started = Instant::now();
    let outcome = load_with(routes, 1024, 30);
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    assert!(started.elapsed() < Duration::from_secs(10));
}
