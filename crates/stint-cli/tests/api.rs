//! `stint api` and the MCP tool behind it, against a local server.
use std::io::Write;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};
use stint_testing::{FixtureServer, Route};

const STINT: &str = env!("CARGO_BIN_EXE_stint");

fn app() -> (tokio::runtime::Runtime, FixtureServer) {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let page = r#"<button>more</button><script>
      fetch('/api/users?page=1&token=s3cret');
      fetch('/api/users/42');
      fetch('/api/users/43');
      fetch('/missing');
      document.querySelector('button').addEventListener('click', () => fetch('/api/search?q=tea'));
    </script>"#;
    let json = |body| Route::text("application/json", body);
    let routes = vec![
        ("/", Route::html(page)),
        ("/api/users", json(r#"[{"id":1,"name":"Pat"},{"id":2}]"#)),
        ("/api/users/42", json(r#"{"id":42,"name":"Pat"}"#)),
        ("/api/users/43", json(r#"{"id":43,"name":null}"#)),
        ("/api/search", json("[]")),
    ];
    let server = runtime.block_on(FixtureServer::start(routes)).unwrap();
    (runtime, server)
}

fn stint(args: &[&str]) -> Output {
    Command::new(STINT).args(args).output().unwrap()
}

#[test]
fn a_page_is_described_and_its_clients_run() {
    let (_runtime, server) = app();
    let dir = std::env::temp_dir().join(format!("stint-api-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    for name in ["client.py", "client.mjs", "client.ts"] {
        let file = dir.join(name);
        let file = file.to_str().unwrap();
        let output = stint(&[
            "api",
            "--check",
            "--settle",
            "0",
            "-o",
            file,
            &server.url("/"),
        ]);
        assert!(output.status.success(), "{output:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        let endpoints = report["endpoints"].as_array().unwrap();
        let paths: Vec<_> = endpoints
            .iter()
            .map(|e| e["path"].as_str().unwrap())
            .collect();
        assert_eq!(paths, ["/api/users", "/api/users/{user_id}", "/missing"]);
        assert_eq!(endpoints[0]["check"], "ok");
        assert_eq!(endpoints[0]["response"]["items"]["required"], json!(["id"]));
        let name = &endpoints[1]["response"]["properties"]["name"];
        assert_eq!(name["type"], json!(["string", "null"]));

        let source = std::fs::read_to_string(file).unwrap();
        let printed = String::from_utf8(output.stdout).unwrap();
        for value in ["s3cret", "Pat", "42", "127.0.0.1"] {
            assert!(
                !source.contains(value) && !printed.contains(value),
                "{value}"
            );
        }
        assert!(!source.contains("missing"));
        // A second run must not replace the file.
        assert!(
            !stint(&["api", "-o", file, &server.url("/")])
                .status
                .success()
        );
    }
    let python = "import sys; from client import Client; \
        print(Client(sys.argv[1]).get_users_by_id(42)['id'])";
    let node = "import('./client.mjs').then(async m => \
        console.log((await new m.Client(process.argv[1]).getUsersById(42)).id))";
    for (program, flag, script) in [("python3", "-c", python), ("node", "-e", node)] {
        match Command::new(program)
            .args([flag, script, &server.base()])
            .current_dir(&dir)
            .output()
        {
            Ok(output) => assert_eq!(output.stdout, b"42\n", "{output:?}"),
            Err(error) => eprintln!("{program} not run: {error}"),
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn unknown_languages_are_refused_and_checks_are_opt_in() {
    let (_runtime, server) = app();
    let output = stint(&["api", "-o", "client.rb", &server.url("/")]);
    assert!(!output.status.success());
    // The page's own requests are the only ones made without --check.
    let output = stint(&["api", "--settle", "0", &server.url("/")]);
    assert!(output.status.success());
    assert!(
        !String::from_utf8(output.stdout)
            .unwrap()
            .contains("\"check\"")
    );
}

#[test]
fn mcp_records_only_when_asked_and_includes_clicks() {
    let (_runtime, server) = app();
    let mut child = Command::new(STINT)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for (name, arguments) in [
        ("navigate", json!({"url":server.url("/")})),
        ("api", json!({})),
        ("api", json!({"url":server.url("/")})),
        ("click", json!({"selector":"button"})),
        ("api", json!({})),
        ("api", json!({"language":"typescript"})),
    ] {
        let call = json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
            "params":{"name":name,"arguments":arguments}});
        writeln!(input, "{call}").unwrap();
    }
    drop(input);
    let output = child.wait_with_output().unwrap();
    let results: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap()["result"].take())
        .collect();
    let text = |i: usize| results[i]["content"][0]["text"].as_str().unwrap();
    assert_eq!(results[1]["isError"], true);
    assert!(text(2).contains("/api/users/{user_id}") && !text(2).contains("search"));
    assert!(text(4).contains("/api/search"));
    assert!(text(5).contains("getSearch("));
}
