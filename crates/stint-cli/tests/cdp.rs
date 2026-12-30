use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use stint_testing::{FixtureServer, Route};
use tungstenite::Message;

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn discover_navigate_evaluate_and_reload() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let site = rt
        .block_on(FixtureServer::start(vec![(
            "/",
            Route::html("<p>before</p>"),
        )]))
        .unwrap();
    let mut server = Server(
        Command::new(env!("CARGO_BIN_EXE_stint"))
            .args(["cdp", "--port", "0"])
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut line = String::new();
    let mut log = BufReader::new(server.0.stderr.take().unwrap());
    log.read_line(&mut line).unwrap();
    let ws = line.split_whitespace().last().unwrap();
    let host = ws.strip_prefix("ws://").unwrap().split('/').next().unwrap();
    let mut stream = TcpStream::connect(host).unwrap();
    write!(stream, "GET /json/version HTTP/1.1\r\nHost: {host}\r\n\r\n").unwrap();
    let mut discovery = String::new();
    stream.read_to_string(&mut discovery).unwrap();
    assert!(discovery.contains(ws));
    let (mut socket, _) = tungstenite::connect(ws).unwrap();
    let events = std::cell::RefCell::new(Vec::new());
    let mut call = |method: &str, params: Value| {
        socket
            .send(Message::Text(
                json!({"id":7,"method":method,"params":params})
                    .to_string()
                    .into(),
            ))
            .unwrap();
        loop {
            let data: Value =
                serde_json::from_str(socket.read().unwrap().to_text().unwrap()).unwrap();
            if data["id"] == 7 {
                break data;
            }
            events.borrow_mut().push(data);
        }
    };
    assert_eq!(
        call("Page.navigate", json!({"url":site.url("/")}))["result"]["frameId"],
        "1"
    );
    let expression =
        "sessionStorage.x='ok'; document.querySelector('p').textContent='after'; [1,2]";
    assert_eq!(
        call(
            "Runtime.evaluate",
            json!({"expression":expression,"returnByValue":true})
        )["result"]["result"]["value"],
        json!([1, 2])
    );
    assert!(
        call("DOM.getOuterHTML", json!({"nodeId":1}))["result"]["outerHTML"]
            .as_str()
            .unwrap()
            .contains("<p>after</p>")
    );
    let awaited = call(
        "Runtime.evaluate",
        json!({"expression":"new Promise(resolve=>setTimeout(()=>resolve(42),10))","awaitPromise":true,"returnByValue":true}),
    );
    assert_eq!(awaited["result"]["result"]["value"], 42);
    let root = call("DOM.getDocument", json!({"depth":-1}))["result"]["root"].clone();
    assert_eq!(root["children"][0]["nodeName"], "HTML");
    let node =
        call("DOM.querySelector", json!({"nodeId":1,"selector":"p"}))["result"]["nodeId"].clone();
    assert!(node.as_u64().unwrap() > 1);
    assert_eq!(
        call(
            "DOM.querySelectorAll",
            json!({"nodeId":1,"selector":"body p"})
        )["result"]["nodeIds"],
        json!([node])
    );
    assert_eq!(
        call(
            "DOM.setAttributeValue",
            json!({"nodeId":node,"name":"id","value":"selected"})
        )["result"],
        json!({})
    );
    assert_eq!(
        call("DOM.getAttributes", json!({"nodeId":node}))["result"]["attributes"],
        json!(["id", "selected"])
    );
    assert_eq!(
        call("DOM.getOuterHTML", json!({"nodeId":node}))["result"]["outerHTML"],
        r#"<p id="selected">after</p>"#
    );
    let handle =
        call("DOM.resolveNode", json!({"nodeId":node}))["result"]["object"]["objectId"].clone();
    assert_eq!(
        call("DOM.requestNode", json!({"objectId":handle}))["result"]["nodeId"],
        node
    );
    assert!(call("DOM.querySelector", json!({"nodeId":1,"selector":"["}))["error"].is_object());
    let object = call(
        "Runtime.evaluate",
        json!({"expression":"({x:42,get bad(){throw Error('not called')}})","objectGroup":"test"}),
    )["result"]["result"]["objectId"]
        .clone();
    let props = call(
        "Runtime.getProperties",
        json!({"objectId":object,"ownProperties":true}),
    );
    assert_eq!(props["result"]["result"][0]["value"]["value"], 42.0);
    assert_eq!(props["result"]["result"][1]["get"]["type"], "function");
    call("Runtime.releaseObjectGroup", json!({"objectGroup":"test"}));
    assert!(
        call("Runtime.getProperties", json!({"objectId":object}))["result"]["exceptionDetails"]
            .is_object()
    );
    let promise = call(
        "Runtime.evaluate",
        json!({"expression":"Promise.resolve(123)"}),
    )["result"]["result"]["objectId"]
        .clone();
    assert_eq!(
        call(
            "Runtime.awaitPromise",
            json!({"promiseObjectId":promise,"returnByValue":true})
        )["result"]["result"]["value"],
        123
    );
    assert_eq!(
        call("Runtime.addBinding", json!({"name":"report"}))["result"],
        json!({})
    );
    call("Page.reload", json!({}));
    call("Runtime.evaluate", json!({"expression":"report('ready')"}));
    assert!(
        events
            .borrow()
            .iter()
            .any(|e| e["method"] == "Runtime.bindingCalled" && e["params"]["payload"] == "ready")
    );
    call("Runtime.removeBinding", json!({"name":"report"}));
    assert_eq!(
        call("Runtime.evaluate", json!({"expression":"typeof report"}))["result"]["result"]["value"],
        "undefined"
    );
    assert_eq!(
        call("Runtime.evaluate", json!({"expression":"sessionStorage.x"}))["result"]["result"]["value"],
        "ok"
    );
    assert_eq!(call("No.suchMethod", json!({}))["error"]["code"], -32601);
    call("Page.close", json!({}));
}

#[test]
fn standalone_bidi_creates_navigates_and_evaluates() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let site = rt
        .block_on(FixtureServer::start(vec![(
            "/",
            Route::html("<title>BiDi</title>"),
        )]))
        .unwrap();
    let mut server = Server(
        Command::new(env!("CARGO_BIN_EXE_stint"))
            .args(["cdp", "--port", "0"])
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut line = String::new();
    BufReader::new(server.0.stderr.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let ws = line
        .split_whitespace()
        .last()
        .unwrap()
        .replace("/devtools/page/1", "/session");
    let (mut socket, _) = tungstenite::connect(ws.as_str()).unwrap();
    let mut n = 0;
    let mut call = |method: &str, params: Value| {
        n += 1;
        socket
            .send(Message::Text(
                json!({"id":n,"method":method,"params":params})
                    .to_string()
                    .into(),
            ))
            .unwrap();
        let response: Value =
            serde_json::from_str(socket.read().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(response["type"], "success", "{response}");
        response["result"].clone()
    };
    call("session.new", json!({"capabilities":{}}));
    let ctx = call("browsingContext.create", json!({"type":"tab"}))["context"].clone();
    call(
        "browsingContext.navigate",
        json!({"context":ctx,"url":site.url("/"),"wait":"complete"}),
    );
    let evaluated = call(
        "script.evaluate",
        json!({"target":{"context":ctx},"expression":"Promise.resolve(document.title)","awaitPromise":true}),
    );
    assert_eq!(evaluated["result"], json!({"type":"string","value":"BiDi"}));
    call("session.end", json!({}));
}

/// A client that keeps the events it is sent.
struct Client {
    socket: tungstenite::WebSocket<tungstenite::stream::MaybeTlsStream<TcpStream>>,
    next: u64,
    events: Vec<Value>,
}
impl Client {
    fn send(&mut self, method: &str, params: Value) -> u64 {
        self.next += 1;
        let command = json!({"id":self.next,"method":method,"params":params});
        let command = Message::Text(command.to_string().into());
        self.socket.send(command).unwrap();
        self.next
    }
    fn read(&mut self) -> Value {
        serde_json::from_str(self.socket.read().unwrap().to_text().unwrap()).unwrap()
    }
    fn answer(&mut self, id: u64) -> Value {
        loop {
            let data = self.read();
            if data["id"] == id {
                return data;
            }
            self.events.push(data);
        }
    }
    /// The answer to an earlier command, which others may have overtaken.
    fn event_or_answer(&mut self, id: u64) -> Value {
        match self.events.iter().position(|e| e["id"] == id) {
            Some(at) => self.events.remove(at),
            None => self.answer(id),
        }
    }
    fn call(&mut self, method: &str, params: Value) -> Value {
        let id = self.send(method, params);
        let answer = self.answer(id);
        assert!(answer["error"].is_null(), "{method}: {answer}");
        answer["result"].clone()
    }
    fn value(&mut self, expression: &str) -> Value {
        let ask = json!({"expression":expression,"awaitPromise":true,"returnByValue":true});
        self.call("Runtime.evaluate", ask)["result"]["value"].clone()
    }
    /// The next event of this kind, whether it came already or not.
    fn event(&mut self, method: &str) -> Value {
        loop {
            if let Some(at) = self.events.iter().position(|e| e["method"] == method) {
                return self.events.remove(at)["params"].clone();
            }
            let data = self.read();
            self.events.push(data);
        }
    }
}

#[test]
fn requests_cookies_and_the_console_are_seen_and_changed() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let page = "<title>t</title><script>console.log('hello');\
        fetch('/data').then(r => r.text()).then(t => globalThis.got = t)</script>";
    let site = rt
        .block_on(FixtureServer::start(vec![
            ("/", Route::html(page)),
            ("/data", Route::text("text/plain", "real")),
            ("/echo", Route::EchoRequest),
        ]))
        .unwrap();
    let mut server = Server(
        Command::new(env!("CARGO_BIN_EXE_stint"))
            .args(["cdp", "--port", "0"])
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut line = String::new();
    BufReader::new(server.0.stderr.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let (socket, _) = tungstenite::connect(line.split_whitespace().last().unwrap()).unwrap();
    let mut client = Client {
        socket,
        next: 0,
        events: Vec::new(),
    };

    // A page's requests, its console and the bodies it had.
    client.call("Page.navigate", json!({"url":site.url("/")}));
    let document = client.event("Network.requestWillBeSent");
    assert_eq!(
        (&document["type"], &document["requestId"]),
        (&json!("Document"), &document["loaderId"])
    );
    let said = client.event("Runtime.consoleAPICalled");
    assert_eq!(said["args"][0]["value"], "hello");
    let data = client.event("Network.requestWillBeSent");
    assert_eq!(data["request"]["url"], site.url("/data"));
    while client.event("Network.loadingFinished")["requestId"] != data["requestId"] {}
    let body = client.call(
        "Network.getResponseBody",
        json!({"requestId":data["requestId"]}),
    );
    assert_eq!(body["body"], "real");
    while client.event("Page.lifecycleEvent")["name"] != "networkIdle" {}

    // Who asks, and with what.
    client.call(
        "Network.setExtraHTTPHeaders",
        json!({"headers":{"X-Tea":"green"}}),
    );
    client.call(
        "Emulation.setUserAgentOverride",
        json!({"userAgent":"Tea/1","acceptLanguage":"de"}),
    );
    client.call(
        "Network.setCookies",
        json!({"cookies":[{"name":"a","value":"1","url":site.url("/")}]}),
    );
    client.call("Page.navigate", json!({"url":site.url("/echo")}));
    let text = client.value("document.body.textContent + navigator.userAgent + navigator.language");
    let text = text.as_str().unwrap().to_ascii_lowercase();
    for part in [
        "x-tea:green",
        "user-agent:tea/1",
        "accept-language:de",
        "cookie:a=1",
    ] {
        assert!(text.replace(": ", ":").contains(part), "{part}: {text}");
    }
    assert!(text.ends_with("tea/1de"), "{text}");
    let kept = client.call("Network.getCookies", json!({}));
    assert_eq!(
        (&kept["cookies"][0]["name"], &kept["cookies"][0]["session"]),
        (&json!("a"), &json!(true))
    );
    client.call(
        "Network.deleteCookies",
        json!({"name":"a","url":site.url("/")}),
    );
    assert_eq!(
        client.call("Storage.getCookies", json!({})),
        json!({"cookies":[]})
    );

    // A request held while the page that made it still loads.
    client.events.clear();
    client.call("Fetch.enable", json!({"patterns":[{"urlPattern":"*"}]}));
    let load = client.send("Page.navigate", json!({"url":site.url("/")}));
    let held = client.event("Fetch.requestPaused");
    client.call(
        "Fetch.continueRequest",
        json!({"requestId":held["requestId"]}),
    );
    let held = client.event("Fetch.requestPaused");
    assert_eq!(held["request"]["url"], site.url("/data"));
    // "mock"
    client.call(
        "Fetch.fulfillRequest",
        json!({"requestId":held["requestId"],"responseCode":200,"body":"bW9jaw=="}),
    );
    client.answer(load);
    let wait = "new Promise(r => { const t = setInterval(() => globalThis.got && (clearInterval(t), r(got)), 5) })";
    assert_eq!(client.value(wait), "mock");
    client.call("Fetch.disable", json!({}));

    // One script waits for what a later one does.
    let ask = json!({"expression":"new Promise(r => globalThis.settle = r)","awaitPromise":true,"returnByValue":true});
    let waiting = client.send("Runtime.evaluate", ask);
    client.value("settle('done')");
    assert_eq!(
        client.event_or_answer(waiting)["result"]["result"]["value"],
        "done"
    );

    // A page written anew loads again.
    client.events.clear();
    client.value("document.open(); document.write('<p>anew</p>'); document.close()");
    while client.event("Page.lifecycleEvent")["name"] != "load" {}
    assert_eq!(client.value("document.body.textContent"), "anew");

    // One that does not come leaves the client a page to go on with.
    let gone = client.call("Page.navigate", json!({"url":"http://127.0.0.1:1/"}));
    assert!(gone["errorText"].is_string());
    assert_eq!(client.value("1 + 1"), 2);
    client.event("Network.loadingFailed");
    client.call("Browser.close", json!({}));
}

#[test]
fn a_page_that_a_script_leaves_is_followed_and_announced() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let late = "<p>one</p><script>setTimeout(() => location.href = '/end', 50)</script>";
    let site = rt
        .block_on(FixtureServer::start(vec![
            ("/late", Route::html(late)),
            ("/end", Route::html("<title>end</title>")),
        ]))
        .unwrap();
    let mut server = Server(
        Command::new(env!("CARGO_BIN_EXE_stint"))
            .args(["cdp", "--port", "0"])
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut line = String::new();
    BufReader::new(server.0.stderr.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let (socket, _) = tungstenite::connect(line.split_whitespace().last().unwrap()).unwrap();
    let mut client = Client {
        socket,
        next: 0,
        events: Vec::new(),
    };
    client.call("Page.navigate", json!({"url":site.url("/late")}));
    let first = client.event("Page.frameNavigated");
    assert_eq!(first["frame"]["url"], site.url("/late"));
    // Nobody asks for anything, and the page goes on by itself.
    let next = client.event("Page.frameNavigated");
    assert_eq!(next["frame"]["url"], site.url("/end"));
    assert_ne!(next["frame"]["loaderId"], first["frame"]["loaderId"]);
    // The script that leaves the page is answered before it is gone.
    let source = json!({"expression":"location.href = '/late', Promise.resolve('left')","awaitPromise":true,"returnByValue":true});
    let left = client.call("Runtime.evaluate", source);
    assert_eq!(left["result"]["value"], "left", "{left}");
    let next = client.event("Page.frameNavigated");
    assert_eq!(next["frame"]["url"], site.url("/late"));
}

#[test]
fn a_watched_response_reaches_the_page_as_it_comes() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let page = "<script>onclick = async () => {\
        const reader = (await fetch('/slow')).body.getReader();\
        await reader.read(); console.log('first'); await reader.read(); fetch('/endless') }</script>";
    let slow = |after| Route::Chunked {
        content_type: "text/plain",
        chunks: vec![(0, b"a".to_vec()), (after, b"b".to_vec())],
    };
    let site = rt
        .block_on(FixtureServer::start(vec![
            ("/", Route::html(page)),
            ("/slow", slow(400)),
            ("/endless", slow(60_000)),
        ]))
        .unwrap();
    let mut server = Server(
        Command::new(env!("CARGO_BIN_EXE_stint"))
            .args(["cdp", "--port", "0"])
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut line = String::new();
    BufReader::new(server.0.stderr.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let (socket, _) = tungstenite::connect(line.split_whitespace().last().unwrap()).unwrap();
    let mut client = Client {
        socket,
        next: 0,
        events: Vec::new(),
    };
    client.call("Page.navigate", json!({"url":site.url("/")}));
    let document = client.event("Network.loadingFinished");
    client.call("Runtime.evaluate", json!({"expression":"onclick(), 1"}));
    // The page has the first part before the whole is there.
    let first = client.event("Runtime.consoleAPICalled");
    assert_eq!(first["args"][0]["value"], "first");
    let early = |e: &Value| e["method"] == "Network.loadingFinished";
    assert!(!client.events.iter().any(early), "{:?}", client.events);
    let whole = client.event("Network.loadingFinished");
    assert_ne!(whole["requestId"], document["requestId"]);
    let body = client.call(
        "Network.getResponseBody",
        json!({"requestId":whole["requestId"]}),
    );
    assert_eq!(body["body"], "ab");
    // One that does not end keeps nobody from working the page.
    while client.event("Network.requestWillBeSent")["request"]["url"] != site.url("/endless") {}
    let started = std::time::Instant::now();
    for _ in 0..3 {
        assert_eq!(client.value("1 + 1"), 2);
    }
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
    // It ends with its page.
    client.call("Page.navigate", json!({"url":"about:blank"}));
    let failed = client.event("Network.loadingFailed");
    assert_eq!(failed["errorText"], "net::ERR_ABORTED", "{failed}");
}

/// A server for DevTools with these options, and a client of its page.
fn devtools(options: &[&str]) -> (Server, Client) {
    let mut server = Server(
        Command::new(env!("CARGO_BIN_EXE_stint"))
            .args(["cdp", "--port", "0"])
            .args(options)
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut line = String::new();
    BufReader::new(server.0.stderr.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let (socket, _) = tungstenite::connect(line.split_whitespace().last().unwrap()).unwrap();
    let client = Client {
        socket,
        next: 0,
        events: Vec::new(),
    };
    (server, client)
}

#[test]
fn a_client_works_within_a_pages_frames() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let page = "<body style='margin:0'><div style='height:100px'></div>\
        <iframe name=inner src=/inner width=300 height=200></iframe>";
    let inner = "<body style='margin:0'><input id=q><button onclick='q.value += 1'>add</button>\
        <script>console.log('from inside')</script>";
    let site = rt
        .block_on(FixtureServer::start(vec![
            ("/", Route::html(page)),
            ("/inner", Route::html(inner)),
            ("/other", Route::html("<p>other</p>")),
        ]))
        .unwrap();
    let (_server, mut client) = devtools(&["--frames"]);
    client.call("Page.navigate", json!({"url":site.url("/")}));
    let attached = client.event("Page.frameAttached");
    let frame = attached["frameId"].clone();
    let tree = client.call("Page.getFrameTree", json!({}))["frameTree"].clone();
    assert_eq!(attached["parentFrameId"], tree["frame"]["id"]);
    let child = &tree["childFrames"][0]["frame"];
    assert_eq!((&child["id"], &child["name"]), (&frame, &json!("inner")));
    assert_eq!(child["url"], site.url("/inner"));
    let context = loop {
        let context = client.event("Runtime.executionContextCreated")["context"].clone();
        if context["auxData"]["frameId"] == frame {
            break context["id"].clone();
        }
    };
    let said = client.event("Runtime.consoleAPICalled");
    assert_eq!(said["executionContextId"], context);

    // Scripts, handles and nodes are the frame's own.
    let ask = |script: &str| json!({"expression":script,"contextId":context,"returnByValue":true});
    let asked = client.call("Runtime.evaluate", ask("[location.pathname, innerWidth]"));
    assert_eq!(asked["result"]["value"], json!(["/inner", 300]));
    let button = client.call(
        "Runtime.evaluate",
        json!({"expression":"document.querySelector('button')","contextId":context}),
    )["result"]["objectId"]
        .clone();
    let of = json!({"objectId":button});
    let quad = client.call("DOM.getContentQuads", of.clone())["quads"][0].clone();
    assert!(quad[1].as_f64().unwrap() >= 100.0, "{quad}");
    let node = client.call("DOM.describeNode", of)["node"]["backendNodeId"].clone();
    let html = client.call("DOM.getOuterHTML", json!({"backendNodeId":node}));
    assert!(html["outerHTML"].as_str().unwrap().contains(">add<"));
    let owner = client.call("DOM.getFrameOwner", json!({"frameId":frame}))["backendNodeId"].clone();
    let owner = client.call("DOM.describeNode", json!({"backendNodeId":owner}))["node"].clone();
    assert_eq!(
        (&owner["localName"], &owner["frameId"]),
        (&json!("iframe"), &frame)
    );

    // The mouse and the keys reach what is under them and has the focus.
    let point = (
        quad[0].as_f64().unwrap() + 2.0,
        quad[1].as_f64().unwrap() + 2.0,
    );
    for kind in ["mousePressed", "mouseReleased"] {
        client.call(
            "Input.dispatchMouseEvent",
            json!({"type":kind,"x":point.0,"y":point.1,"button":"left","clickCount":1}),
        );
    }
    client.call("Runtime.evaluate", ask("q.focus()"));
    client.call("Input.insertText", json!({"text":"b"}));
    let typed = client.call("Runtime.evaluate", ask("q.value"));
    assert_eq!(typed["result"]["value"], "1b");

    // It goes to another document, and its context with it.
    client.events.clear();
    let asked = json!({"frameId":frame,"url":site.url("/other")});
    let moved = client.call("Page.navigate", asked);
    let navigated = client.event("Page.frameNavigated")["frame"].clone();
    assert_eq!(
        (&navigated["id"], &navigated["loaderId"]),
        (&frame, &moved["loaderId"])
    );
    let gone = client.send("Runtime.evaluate", ask("1"));
    assert!(client.answer(gone)["error"].is_object());
    let world = client.call(
        "Page.createIsolatedWorld",
        json!({"frameId":frame,"worldName":"w"}),
    );
    let text = json!({"expression":"document.body.textContent","contextId":world["executionContextId"],"returnByValue":true});
    assert_eq!(
        client.call("Runtime.evaluate", text)["result"]["value"],
        "other"
    );
    client.value("document.querySelector('iframe').remove()");
    assert_eq!(client.event("Page.frameDetached")["frameId"], frame);
}

#[test]
fn a_client_saves_files_meets_new_windows_and_sets_the_time_zone() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let page = "<a id=file href=/report>report</a><a id=window target=_blank href=/two>two</a>";
    let named = [(
        "Content-Disposition",
        "attachment; filename=\"../re port.csv\"".to_owned(),
    )];
    let site = rt
        .block_on(FixtureServer::start(vec![
            ("/", Route::html(page)),
            ("/report", Route::html_with("a,b", &named)),
            ("/two", Route::html("<title>two</title>")),
        ]))
        .unwrap();
    let folder = std::env::temp_dir().join(format!("stint-cdp-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let (_server, mut client) = devtools(&[]);
    client.call(
        "Browser.setDownloadBehavior",
        json!({"behavior":"allow","downloadPath":folder,"eventsEnabled":true}),
    );
    client.call("Target.setDiscoverTargets", json!({"discover":true}));
    client.call(
        "Emulation.setTimezoneOverride",
        json!({"timezoneId":"Asia/Tokyo"}),
    );
    client.call("Page.navigate", json!({"url":site.url("/")}));
    assert_eq!(client.value("new Date(0).getHours()"), 9);
    client.value("document.querySelector('#file').click(), 1");
    let begun = client.event("Browser.downloadWillBegin");
    assert_eq!(begun["url"], site.url("/report"));
    while client.event("Browser.downloadProgress")["state"] != "completed" {}
    // The server names the file, and not where it goes.
    let name = begun["suggestedFilename"].as_str().unwrap();
    assert!(!name.contains('/'), "{name}");
    assert_eq!(std::fs::read(folder.join(name)).unwrap(), b"a,b");
    // The page is still there, and opens another beside it.
    client.value("document.querySelector('#window').click(), 1");
    loop {
        let made = client.event("Target.targetCreated")["targetInfo"].clone();
        if made["openerId"].is_string() {
            break;
        }
    }
    assert_eq!(client.value("location.pathname"), "/");
    std::fs::remove_file(folder.join(name)).unwrap();
    std::fs::remove_dir(&folder).unwrap();
}
