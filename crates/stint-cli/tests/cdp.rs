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
