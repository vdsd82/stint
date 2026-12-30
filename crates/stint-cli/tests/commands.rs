//! The commands that save a file, watch a page and audit one.
use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};
use stint_testing::{FixtureServer, Route};

/// A directory that goes when the test is done.
struct Folder(PathBuf);
impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("stint-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_stint"))
            .args(args)
            .current_dir(&self.0)
            .output()
            .unwrap()
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn site(routes: Vec<(&'static str, Route)>) -> (tokio::runtime::Runtime, FixtureServer) {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let server = runtime.block_on(FixtureServer::start(routes)).unwrap();
    (runtime, server)
}

fn code(output: &Output) -> i32 {
    output.status.code().unwrap()
}

#[test]
fn a_file_is_saved_under_its_own_name_and_never_over_another() {
    let named = [(
        "Content-Disposition",
        "attachment; filename=\"/etc/report.csv\"".to_owned(),
    )];
    let (_runtime, site) = site(vec![
        ("/file", Route::html_with("a,b", &named)),
        ("/", Route::html("<a href=/file>get it</a>")),
    ]);
    let folder = Folder::new("save");
    let saved = folder.run(&["download", &site.url("/file")]);
    assert_eq!(code(&saved), 0, "{saved:?}");
    let read = |name: &str| std::fs::read_to_string(folder.0.join(name)).unwrap();
    assert_eq!(read("report.csv"), "a,b");
    std::fs::write(folder.0.join("report.csv"), "mine").unwrap();
    let again = folder.run(&["download", &site.url("/file")]);
    assert_ne!(code(&again), 0);
    assert_eq!(read("report.csv"), "mine");
    let clicked = folder.run(&["download", &site.url("/"), "--click", "a", "-o", "b.csv"]);
    assert_eq!(code(&clicked), 0, "{clicked:?}");
    assert_eq!(read("b.csv"), "a,b");
    assert_ne!(code(&folder.run(&["download", &site.url("/gone")])), 0);
}

#[test]
fn a_watched_page_says_what_changed_since_the_last_time() {
    let price = AtomicU32::new(0);
    let page = Route::answer(move |_, _, _| {
        let price = 5 + price.fetch_add(1, Ordering::SeqCst) / 2;
        (200, format!("<p id=price>price {price}</p><p>rest</p>"))
    });
    let (_runtime, site) = site(vec![("/", page.typed("text/html"))]);
    let folder = Folder::new("watch");
    let url = site.url("/");
    let look = || folder.run(&["watch", &url, "--state", "seen", "--selector", "#price"]);
    // Prices 5, 5 and 6.
    assert_eq!([code(&look()), code(&look())], [0, 0]);
    let changed = look();
    assert_eq!(code(&changed), 1);
    let said = String::from_utf8(changed.stdout).unwrap();
    assert!(said.contains("-price 5\n+price 6"), "{said}");
}

#[test]
fn an_audit_names_what_is_amiss_and_can_fail_a_build() {
    let good = "<!doctype html><html lang=en><title>Tea</title><main><h1>Tea</h1><p>Hot</p></main>";
    let (_runtime, site) = site(vec![
        (
            "/bad",
            Route::html("<h1>Tea</h1><img src=/x.png><a href=/gone>gone</a>"),
        ),
        ("/good", Route::html(good)),
    ]);
    let folder = Folder::new("audit");
    let bad = folder.run(&[
        "audit",
        &site.url("/bad"),
        "--json",
        "--links",
        "--settle",
        "0",
        "--fail-on",
        "error",
    ]);
    assert_eq!(code(&bad), 1);
    let report: Value = serde_json::from_slice(&bad.stdout).unwrap();
    let rules: Vec<&Value> = report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|finding| &finding["message"])
        .collect();
    for wanted in ["The page has no title", "Images have no alt text"] {
        assert!(rules.contains(&&json!(wanted)), "{rules:?}");
    }
    assert!(report.to_string().contains("/gone"), "{report}");
    let good = site.url("/good");
    let good = folder.run(&["audit", &good, "--settle", "0", "--fail-on", "error"]);
    assert_eq!(code(&good), 0, "{good:?}");
}

#[test]
fn private_networks_can_be_closed_and_shells_know_the_commands() {
    let (_runtime, site) = site(vec![("/", Route::html("<p>inside"))]);
    let folder = Folder::new("closed");
    let url = site.url("/");
    let shut = folder.run(&["fetch", "--block-private-networks", &url]);
    assert_ne!(code(&shut), 0);
    assert!(!String::from_utf8_lossy(&shut.stdout).contains("inside"));
    for shell in ["bash", "zsh", "fish"] {
        let script = folder.run(&["completions", shell]);
        assert_eq!(code(&script), 0);
        assert!(String::from_utf8_lossy(&script.stdout).contains("download"));
    }
}
