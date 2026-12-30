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
fn a_selector_reads_what_the_page_shows() {
    let page = "<style>.gone { display: none }</style><p class=gone>secret</p>\
        <p>open<b class=gone>secret</b></p><div class=gone><p>secret</p></div><p></p>";
    assert_eq!(read(page, &[]), json!(["open", ""]));
}

#[test]
fn a_snapshot_outlines_what_the_page_shows() {
    let page = "<style>.gone { display: none } .veiled { visibility: hidden }\
          .back { visibility: visible } @media print { .print { display: none } }</style>\
        <h2 class=gone>secret</h2><button class=print>Buy<i class=gone>secret</i></button>\
        <div class=gone><button>secret</button><label for=q>secret</label></div>\
        <input id=q placeholder=Search>\
        <nav class=veiled><a href=/a>secret</a><a href=/b class=back>Open</a></nav>\
        <button aria-hidden=true>secret</button><button hidden>secret</button>";
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let routes = vec![("/", Route::html(page))];
    let server = runtime.block_on(FixtureServer::start(routes)).unwrap();
    let outline = |selector: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_stint"))
            .args(["query", &server.url("/"), "--format", "snapshot"])
            .args(["--selector", selector])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let outline: Value = serde_json::from_slice(&output.stdout).unwrap();
        let nodes = outline["nodes"].as_array().unwrap().iter();
        nodes
            .map(|node| json!([node["role"], node["name"]]))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        outline("body"),
        [
            json!(["button", "Buy"]),
            json!(["textbox", "Search"]),
            json!(["link", "Open"])
        ]
    );
    assert_eq!(outline("nav"), [json!(["link", "Open"])]);
    assert!(outline(".gone button").is_empty());
}

#[test]
fn external_stylesheets_count_in_every_text_format() {
    let page = "<link rel=stylesheet href=/a.css><link rel=stylesheet href=/gone.css>\
        <h1 class=a>secret</h1><button class=a>secret</button><p>shown</p><script>1</script>";
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let routes = vec![
        ("/", Route::html(page)),
        ("/a.css", Route::text("text/css", ".a { display: none }")),
    ];
    let server = runtime.block_on(FixtureServer::start(routes)).unwrap();
    let run = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_stint"))
            .args(args)
            .arg(server.url("/"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    for format in ["text", "markdown", "snapshot"] {
        let read = run(&["query", "--format", format]);
        assert!(!read.contains("secret"), "{format}: {read}");
    }
    assert_eq!(run(&["query", "--selector", ".a, p"]), "[\"shown\"]\n");
    assert_eq!(run(&["fetch"]), "shown\n");
    assert_eq!(
        run(&["fetch", "--no-stylesheets"]),
        "secret\nsecret\nshown\n"
    );
    // Only what prints text asks for a stylesheet, as the missing one shows.
    let asked = |args: &[&str]| run(args).contains("gone.css");
    assert!(asked(&["fetch", "--json", "--dump", "text"]));
    assert!(!asked(&["fetch", "--json", "--dump", "none"]));
    assert!(!asked(&[
        "fetch",
        "--json",
        "--dump",
        "text",
        "--no-stylesheets"
    ]));
}

#[test]
fn the_pages_of_one_fetch_share_their_service_workers() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let routes = vec![
        (
            "/",
            Route::html("one<script>navigator.serviceWorker.register('/sw.js')</script>"),
        ),
        (
            "/next",
            Route::html(
                "<p>no</p><script>fetch('/x').then(r => r.text()).then(t => document.querySelector('p').textContent = t)</script>",
            ),
        ),
        (
            "/sw.js",
            Route::script("onfetch = e => e.respondWith(new Response('served'))"),
        ),
    ];
    let server = runtime.block_on(FixtureServer::start(routes)).unwrap();
    let run = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_stint"))
            .arg("fetch")
            .args(args)
            .args([server.url("/"), server.url("/next")])
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap()
    };
    assert!(run(&[]).contains("served"));
    assert!(!run(&["--no-workers"]).contains("served"));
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

/// Exercise WebKit feedback with a logical width the native engine cannot resolve.
#[cfg(target_os = "macos")]
#[test]
fn a_picture_tells_the_page_its_real_sizes() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let page = "<style>body{margin:0} .row{display:flex} .row>div{inline-size:25%}</style>\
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
        json!(["300,50,20,120,50,0,2,40,24 undefined"])
    );
}

#[test]
fn constructed_sheets_and_media_queries_update_layout() {
    let html = r#"<style>#box{width:100px} div{width:10px}</style>
    <div id="box"></div><p></p><script>
    const box=document.querySelector('div'), sheet=new CSSStyleSheet();
    const result=[box.offsetWidth];
    sheet.replaceSync('@media screen and (min-width:1px) { div {width:90px !important} }');
    document.adoptedStyleSheets=[sheet];
    result.push(box.offsetWidth,getComputedStyle(box).getPropertyValue("width"));
    sheet.replaceSync('@media print {div{width:30px!important}}');
    result.push(box.offsetWidth);
    document.styleSheets[0].insertRule('div {width:150px!important}');
    result.push(box.offsetWidth);
    document.querySelector('p').textContent=result.join();
    </script>"#;
    assert_eq!(read(html, &[]), json!(["100,90,90px,100,150"]));
}

#[test]
fn indexeddb_persists_commits_by_origin_and_profile() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let serve = || {
        runtime
            .block_on(FixtureServer::start(vec![("/", Route::html("<body>db"))]))
            .unwrap()
    };
    let first = serve();
    let second = serve();
    let profile = tempfile::tempdir().unwrap();
    let run = |server: &FixtureServer, script: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_stint"))
            .env("STINT_IDB_DIR", profile.path())
            .args(["eval", &server.url("/"), "--script", script])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    let save = r#"new Promise((resolve,reject)=>{
      const request=indexedDB.open('example',1);
      request.onupgradeneeded=()=>request.result.createObjectStore('items').put(new Uint8Array([1,255]),'item');
      request.onsuccess=()=>resolve(request.result.version);
      request.onerror=()=>reject(request.error);
    })"#;
    assert_eq!(run(&first, save), 1);
    assert_eq!(run(&second, "indexedDB.databases()"), json!([]));
    assert_eq!(
        run(
            &first,
            r#"new Promise(resolve=>{
      const request=indexedDB.open('example');
      request.onsuccess=()=>{
        const get=request.result.transaction('items').objectStore('items').get('item');
        get.onsuccess=()=>resolve([...get.result]);
      };
    })"#
        ),
        json!([1, 255])
    );
    assert_eq!(
        run(
            &first,
            "new Promise(ok=>indexedDB.deleteDatabase('example').onsuccess=()=>ok(true))"
        ),
        true
    );
    assert_eq!(run(&first, "indexedDB.databases()"), json!([]));
}

#[test]
fn native_layout_resolves_mixed_tracks_and_flex_growth() {
    let page = r#"<style>
        body{margin:0} main{width:300px;display:grid;grid-template-columns:80px 1fr 2fr;gap:5px}
        section{display:flex;width:calc(300px + 20px);padding:0 10px;box-sizing:border-box}
        section i{flex:1}section b{flex:2}
        footer{display:flex;width:1280px}footer i{flex:0 0 25%}
        </style><main><i></i><b></b><span></span></main><section><i></i><b></b></section><footer><i></i><i></i></footer><p></p>
        <script>document.querySelector('p').textContent=Array.from(document.querySelectorAll('i,b,span'),el=>el.offsetWidth).join()</script>"#;
    assert_eq!(read(page, &[]), json!(["80,70,140,100,200,320,320"]));
}

#[test]
fn a_page_is_worked_by_keyboard_and_pointer_and_says_what_it_did() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let page = r#"<form action=/found><input name=q></form>
        <input type=checkbox><select multiple><option value=1>one<option value=2>two<option value=3>three</select>
        <nav>menu</nav><script>
        const say = (kind, to) => addEventListener(kind, e => console.log(kind, to?.(e) ?? ''), true);
        say('keydown', e => e.key); say('mouseover', e => e.target.localName); say('scroll');
        say('change', e => e.target.localName);
        </script>"#;
    let server = runtime
        .block_on(FixtureServer::start(vec![
            ("/", Route::html(page)),
            ("/found", Route::html("<title>found</title>")),
        ]))
        .unwrap();
    let mut mcp = Command::new(env!("CARGO_BIN_EXE_stint"))
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = mcp.stdin.take().unwrap();
    for (name, arguments) in [
        ("navigate", json!({"url":server.url("/")})),
        ("select", json!({"selector":"select","value":["1","3"]})),
        ("check", json!({"selector":"[type=checkbox]"})),
        ("hover", json!({"selector":"nav"})),
        ("scroll", json!({})),
        ("wait", json!({"time":10})),
        (
            "wait_for",
            json!({"script":"document.querySelectorAll('option:checked').length === 2"}),
        ),
        (
            "set_cookies",
            json!({"cookies":[{"name":"cup","value":"full"}]}),
        ),
        ("get_cookies", json!({})),
        ("type", json!({"selector":"[name=q]","text":"te"})),
        ("console", json!({})),
        ("press", json!({"key":"Enter"})),
        ("clear_cookies", json!({})),
        ("get_cookies", json!({})),
        ("select", json!({"selector":"select","value":"9"})),
    ] {
        let call = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":arguments}});
        writeln!(input, "{call}").unwrap();
    }
    drop(input);
    let output = mcp.wait_with_output().unwrap();
    let answers: Vec<(bool, String)> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| {
            let result = serde_json::from_str::<Value>(line).unwrap()["result"].take();
            let text = result["content"][0]["text"].as_str().unwrap().to_owned();
            (result["isError"] == true, text)
        })
        .collect();
    let failed: Vec<usize> = (0..answers.len()).filter(|i| answers[*i].0).collect();
    assert_eq!(failed, [14], "{answers:?}");
    assert!(
        answers[8].1.contains(r#""domain":"127.0.0.1""#),
        "{}",
        answers[8].1
    );
    let said: Vec<Value> = serde_json::from_str(&answers[10].1).unwrap();
    let said: Vec<&str> = said
        .iter()
        .map(|entry| entry["text"].as_str().unwrap())
        .collect();
    assert_eq!(
        said,
        [
            "change select",
            "change input",
            "mouseover nav",
            "scroll ",
            "keydown t",
            "keydown e"
        ]
    );
    assert!(answers[11].1.contains("/found?q=te"), "{}", answers[11].1);
    assert_eq!(answers[13].1, "[]");
}

#[test]
fn tools_follow_a_page_that_its_scripts_leave() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let page = "<button onclick=\"setTimeout(() => location = '/end', 30)\">go</button>";
    let site = rt
        .block_on(FixtureServer::start(vec![
            ("/", Route::html("<script>location = '/start'</script>")),
            ("/start", Route::html(page)),
            ("/end", Route::html("<h1>end</h1>")),
        ]))
        .unwrap();
    let mut mcp = Command::new(env!("CARGO_BIN_EXE_stint"))
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = mcp.stdin.take().unwrap();
    for (name, arguments) in [
        ("navigate", json!({"url":site.url("/")})),
        ("click", json!({"selector":"button"})),
        ("wait_for", json!({"selector":"h1"})),
        ("evaluate", json!({"script":"location.pathname"})),
        ("evaluate", json!({"script":"location.href = '/start', 1"})),
        ("evaluate", json!({"script":"location.pathname"})),
    ] {
        let call = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":arguments}});
        writeln!(input, "{call}").unwrap();
    }
    drop(input);
    let output = mcp.wait_with_output().unwrap();
    let answers: Vec<String> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| {
            let answer = serde_json::from_str::<Value>(line).unwrap();
            let text = answer["result"]["content"][0]["text"].as_str();
            text.unwrap().to_owned()
        })
        .collect();
    assert!(answers[0].contains("/start"), "{answers:?}");
    assert_eq!(answers[1..], ["ok", "ok", "\"/end\"", "1", "\"/start\""]);
}

#[test]
fn a_page_scrolls_and_loads_more_as_it_does() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let page = r#"<div style="height:3000px">tall</div><button>far</button><p id=more></p><script>
        addEventListener('scroll', () => {
            if (scrollY + innerHeight >= document.documentElement.scrollHeight - 5) more.textContent = 'more';
        });
        </script>"#;
    let server = runtime
        .block_on(FixtureServer::start(vec![("/", Route::html(page))]))
        .unwrap();
    let mut mcp = Command::new(env!("CARGO_BIN_EXE_stint"))
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = mcp.stdin.take().unwrap();
    let script = "const at = document.querySelector('button').getBoundingClientRect().y;\
        scrollTo(0, 500); [scrollY, at - document.querySelector('button').getBoundingClientRect().y]";
    for (name, arguments) in [
        ("navigate", json!({"url":server.url("/")})),
        ("evaluate", json!({"script":script})),
        ("scroll", json!({"to":"bottom"})),
        ("wait_for", json!({"script":"more.textContent === 'more'"})),
    ] {
        let call = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":arguments}});
        writeln!(input, "{call}").unwrap();
    }
    drop(input);
    let output = mcp.wait_with_output().unwrap();
    let answers: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap()["result"].take())
        .collect();
    assert_eq!(answers[1]["content"][0]["text"], "[500,500]");
    assert_ne!(answers[3]["isError"], true, "{}", answers[3]);
}
