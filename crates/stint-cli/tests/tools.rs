use serde_json::{Value, json};
use std::{
    io::Write,
    process::{Command, Stdio},
};

use stint_testing::{FixtureServer, Route};

#[test]
fn mcp_skips_notifications_and_recovers_from_invalid_input() {
    let mut server = Command::new(env!("CARGO_BIN_EXE_stint"))
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = server.stdin.take().unwrap();
    writeln!(input, "invalid").unwrap();
    for request in [
        json!({"jsonrpc":"2.0","method":"initialize","id":1,"params":{"protocolVersion":"2025-06-18"}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","method":"tools/call","id":2,"params":{"name":"read"}}),
        json!({"jsonrpc":"2.0","method":"tools/call","id":3,"params":{"name":"navigate","arguments":{"url":"about:blank"}}}),
        json!({"jsonrpc":"2.0","method":"tools/call","id":4,"params":{"name":"evaluate","arguments":{"script":"Promise.resolve(42)"}}}),
    ] {
        writeln!(input, "{request}").unwrap();
    }
    drop(input);
    let output = server.wait_with_output().unwrap();
    assert!(output.status.success());
    let items = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(items.len(), 5);
    assert_eq!(items[0]["error"]["code"], -32700);
    assert_eq!(items[1]["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(items[2]["result"]["isError"], true);
    assert_eq!(items[3]["result"]["isError"], false);
    assert_eq!(items[4]["result"]["content"][0]["text"], "42");
}

/// A login is a cookie the next page has to send back.
#[test]
fn a_tab_keeps_its_cookies_from_page_to_page_and_a_new_process_has_none() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let server = runtime
        .block_on(FixtureServer::start(vec![
            (
                "/enter",
                Route::SetCookie {
                    cookie: "session=demo; HttpOnly; Path=/".into(),
                },
            ),
            ("/account", Route::EchoHeaders),
        ]))
        .unwrap();
    let visit = |paths: &[&str]| {
        let mut mcp = Command::new(env!("CARGO_BIN_EXE_stint"))
            .arg("mcp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = mcp.stdin.take().unwrap();
        for path in paths {
            let request = json!({"jsonrpc":"2.0","method":"tools/call","id":1,"params":{
                "name":"fetch","arguments":{"url":server.url(path)}}});
            writeln!(input, "{request}").unwrap();
        }
        drop(input);
        String::from_utf8(mcp.wait_with_output().unwrap().stdout).unwrap()
    };
    assert!(visit(&["/enter", "/account"]).contains("cookie:session=demo"));
    assert!(!visit(&["/account"]).contains("session=demo"));
}

#[test]
fn run_local_script_in_blank_page() {
    let path = std::env::temp_dir().join(format!("stint-test-{}.js", std::process::id()));
    let mut file = std::fs::File::create_new(&path).unwrap();
    writeln!(
        file,
        "document.body.textContent='ready'; Promise.resolve(document.body.textContent)"
    )
    .unwrap();
    drop(file);
    let output = Command::new(env!("CARGO_BIN_EXE_stint"))
        .arg("run")
        .arg(&path)
        .output()
        .unwrap();
    std::fs::remove_file(path).unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"\"ready\"\n");
}

/// Load `page` in a tab, as `query` does, and return the text of `selector`.
fn read(page: &str, args: &[&str]) -> Value {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let routes = vec![("/", Route::html(page))];
    let server = runtime.block_on(FixtureServer::start(routes)).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_stint"))
        .args(["query", &server.url("/"), "--selector", "p"])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn a_query_waits_for_late_content_when_told_to() {
    let page = "<p>early</p><script>setTimeout(() => \
        document.querySelector('p').textContent = 'late', 300)</script>";
    assert_eq!(read(page, &[]), json!(["early"]));
    assert_eq!(read(page, &["--settle", "2000"]), json!(["late"]));
}

#[test]
fn an_mcp_screenshot_waits_for_late_content() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    // Ten turns of a timer: they only pass while the page is kept running.
    let page = "<p>early</p><script>let turns = 0; const timer = setInterval(() => { \
        if (++turns == 10) { clearInterval(timer); document.querySelector('p').textContent = 'late'; } \
        }, 50)</script>";
    let routes = vec![("/", Route::html(page))];
    let server = runtime.block_on(FixtureServer::start(routes)).unwrap();
    let mut stint = Command::new(env!("CARGO_BIN_EXE_stint"))
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = stint.stdin.take().unwrap();
    for (name, arguments) in [
        ("navigate", json!({"url": server.url("/")})),
        ("screenshot", json!({"settle": "soon"})),
        ("screenshot", json!({"settle": 0})),
        ("read", json!({"selector": "p"})),
        ("screenshot", json!({})),
        ("read", json!({"selector": "p"})),
    ] {
        let params = json!({"name": name, "arguments": arguments});
        let call = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":params});
        writeln!(input, "{call}").unwrap();
    }
    drop(input);
    let output = stint.wait_with_output().unwrap();
    let results: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap()["result"].take())
        .collect();
    assert_eq!(results[1]["isError"], true);
    assert_eq!(results[3]["content"][0]["text"], r#"["early"]"#);
    assert_eq!(results[4]["content"][0]["type"], "image");
    assert_eq!(results[5]["content"][0]["text"], r#"["late"]"#);
}

/// WebKit knows the width `flex` gives, which the built-in layout guesses.
#[cfg(target_os = "macos")]
#[test]
fn a_picture_tells_the_page_its_real_sizes() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let page = "<style>body{margin:0} .row{display:flex} .row>div{flex:0 0 25%}</style>\
        <div class=row><div id=a></div><div></div></div><p></p><script>\
        const say = () => document.querySelector('p').textContent += document.querySelector('#a').offsetWidth + ' ';\
        say(); addEventListener('resize', say)</script>";
    let server = runtime
        .block_on(FixtureServer::start(vec![("/", Route::html(page))]))
        .unwrap();
    let mut stint = Command::new(env!("CARGO_BIN_EXE_stint"))
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = stint.stdin.take().unwrap();
    for (name, arguments) in [
        ("navigate", json!({"url": server.url("/")})),
        ("screenshot", json!({"settle": 0})),
        ("read", json!({"selector": "p"})),
        ("screenshot", json!({})),
        ("read", json!({"selector": "p"})),
    ] {
        let params = json!({"name": name, "arguments": arguments});
        let call = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":params});
        writeln!(input, "{call}").unwrap();
    }
    drop(input);
    let output = stint.wait_with_output().unwrap();
    let results: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap()["result"].take())
        .collect();
    assert_eq!(results[2]["content"][0]["text"], r#"["640"]"#);
    assert_eq!(results[3]["content"][0]["type"], "image");
    assert_eq!(results[4]["content"][0]["text"], r#"["640 320"]"#);
}

#[test]
fn layout_follows_the_document_and_picks_matching_rules() {
    let page = r#"<style>
        .a.wide, #none { width: 300px } div.b { width: 10px } section > .b { width: 50px }
        .b:not(.c, .d) { height: 20px } ::-bad { width: 1px } .b { width: 70px }
      </style>
      <section><div class="a wide" id="one"></div><div class="b" id="two"></div></section><p></p>
      <svg xmlns="http://www.w3.org/2000/svg"><g><rect x="5" y="6" width="10" height="20"/><path d="M 0 2 L 40 9"/></g></svg>
      <script>
        const one = document.querySelector('#one'), two = document.querySelector('#two'), said = [];
        said.push(one.getBoundingClientRect().width, two.offsetWidth, two.offsetHeight);
        one.style.width = '120px';
        said.push(one.offsetWidth);
        one.className = 'b';
        one.removeAttribute('style');
        said.push(one.offsetWidth);
        const {x, y, width, height} = {...document.querySelector('g').getBBox()};
        said.push(x, y, width, height);
        document.querySelector('p').textContent = said.join() + ' ' + typeof __stintVersion;
      </script>"#;
    assert_eq!(
        read(page, &[]),
        json!(["300,70,20,120,70,0,2,40,24 undefined"])
    );
}
