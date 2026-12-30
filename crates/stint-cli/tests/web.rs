//! How the web's interfaces behave, against what Chromium answers.
//!
//! `web/cases.js` is a page's script. To make `web/expected.txt` again, or to
//! add to it, serve that folder with a page that loads the script, open it in
//! Chromium, and copy what it writes.

use std::collections::BTreeMap;
use std::process::Command;

use stint_testing::{FixtureServer, Route};

/// `name<tab>answer`, a line each.
fn answers(text: &str) -> BTreeMap<&str, &str> {
    text.lines()
        .filter_map(|line| line.split_once('\t'))
        .collect()
}

#[test]
fn pages_get_the_answers_chromium_gives() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let events = |text: &str| text.as_bytes().to_vec();
    let server = runtime
        .block_on(FixtureServer::start(vec![
            (
                "/",
                Route::html("<!doctype html><title>t</title><body><script src=/cases.js></script>"),
            ),
            ("/cases.js", Route::script(include_str!("web/cases.js"))),
            (
                "/sse",
                Route::Chunked {
                    content_type: "text/event-stream",
                    chunks: vec![
                        (0, events(": hi\n\nid: 7\ndata: one\ndata: two\n\n")),
                        (20, events("event: ping\ndata: p")),
                        (20, events("\r\n\r\n")),
                        (1000, events(": bye\n\n")),
                    ],
                },
            ),
        ]))
        .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_stint"))
        .args(["fetch", "--dump", "text"])
        .args(["--wait-selector", "#answers", "--selector", "#answers"])
        .arg(server.url("/"))
        .output()
        .expect("the stint binary runs");
    let text = String::from_utf8_lossy(&output.stdout);
    let errors = String::from_utf8_lossy(&output.stderr);
    let (got, want) = (answers(&text), answers(include_str!("web/expected.txt")));
    let wrong: Vec<String> = want
        .iter()
        .filter(|(name, answer)| got.get(*name) != Some(*answer))
        .map(|(name, answer)| format!("{name}\n  want {answer}\n  got  {:?}", got.get(name)))
        .collect();
    assert!(wrong.is_empty(), "{}\n{errors}", wrong.join("\n"));
    assert_eq!(got.len(), want.len(), "every case has an expected answer");
}
