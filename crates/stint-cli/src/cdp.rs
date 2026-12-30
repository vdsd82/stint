//! Local DevTools endpoint. Each socket owns an isolated browser.
//! No server threads or listeners exist in the normal fetch command.
mod dom;
mod runtime;
use crate::tab::Tab;
use crate::tab::{Shared, Submitted};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    process::ExitCode,
    time::Duration,
};
use stint_js::JsValue;
use stint_net::{Destination, Request};
use tungstenite::{Message, WebSocket};

type Error = Box<dyn std::error::Error>;
type Socket = WebSocket<TcpStream>;

pub fn serve(port: u16) -> ExitCode {
    let listener = match TcpListener::bind(("127.0.0.1", port)) {
        Ok(listener) => listener,
        Err(e) => {
            eprintln!("stint: {e}");
            return ExitCode::FAILURE;
        }
    };
    let addr = listener.local_addr().unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    eprintln!("DevTools listening on ws://{addr}/devtools/page/1");
    for stream in listener.incoming().flatten() {
        let io = runtime.handle().clone();
        std::thread::spawn(move || {
            if let Err(e) = connect(stream, &io) {
                eprintln!("stint cdp: {e}");
            }
        });
    }
    ExitCode::SUCCESS
}

fn connect(mut stream: TcpStream, io: &tokio::runtime::Handle) -> Result<(), Error> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    let addr = stream.local_addr()?;
    let mut head = [0; 8192];
    let started = std::time::Instant::now();
    let path = loop {
        let n = stream.peek(&mut head)?;
        if n == 0 || n == head.len() {
            return Ok(());
        }
        if let Some(end) = head[..n].windows(2).position(|w| w == b"\r\n") {
            break String::from_utf8_lossy(&head[..end])
                .split_whitespace()
                .nth(1)
                .unwrap_or("")
                .to_owned();
        }
        // Don't wait forever on an unterminated request line.
        if n > 1024 || started.elapsed() > Duration::from_secs(5) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(2));
    };
    let ws = format!("ws://{addr}/devtools/page/1");
    if path.starts_with("/json") {
        let mut reader = BufReader::new((&stream).take(8192));
        let mut line = String::new();
        let mut host = false;
        loop {
            line.clear();
            if reader.read_line(&mut line)? == 0 {
                return Ok(());
            }
            if line == "\r\n" {
                break;
            }
            if let Some((key, value)) = line.split_once(':') {
                if key.eq_ignore_ascii_case("host") {
                    host = value.trim() == addr.to_string();
                }
                if key.eq_ignore_ascii_case("origin") {
                    return Ok(());
                }
            }
        }
        if !host {
            return Ok(());
        }
        let response=match path.as_str(){
            "/json/version"|"/json/version/"=>json!({"Browser":"Stint/0.1","Protocol-Version":"1.3","webSocketDebuggerUrl":ws}),
            "/json"|"/json/list"=>json!([{"id":"1","type":"page","url":"about:blank","title":"","webSocketDebuggerUrl":ws}]),
            _=>return Ok(())
        }.to_string();
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            response.len(),
            response
        )?;
        return Ok(());
    }
    if path != "/devtools/page/1" && path != "/session" {
        return Ok(());
    }
    use tungstenite::handshake::server::{Request, Response};
    let mut socket = tungstenite::accept_hdr(stream, move |req: &Request, res: Response| {
        let h = req.headers();
        if h.contains_key("origin")
            || h.get("host").and_then(|v| v.to_str().ok()) != Some(addr.to_string().as_str())
        {
            return Err(tungstenite::http::Response::builder()
                .status(403)
                .body(None)
                .unwrap());
        }
        Ok(res)
    })?;
    socket
        .get_ref()
        .set_read_timeout(Some(Duration::from_secs(300)))?;
    if path == "/session" {
        return crate::bidi::commands(&mut socket, io);
    }
    commands(&mut socket, io)
}

fn start_time() -> f64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_secs_f64()
}

fn send(socket: &mut Socket, data: Value) -> Result<(), Error> {
    socket.send(Message::Text(data.to_string().into()))?;
    Ok(())
}

fn remote(value: JsValue, by_value: bool) -> Value {
    let data = match value {
        JsValue::Undefined => return json!({"type":"undefined"}),
        JsValue::String(s) if by_value => serde_json::from_str(&s).unwrap_or(Value::Null),
        JsValue::String(s) => json!(s),
        JsValue::Bool(b) => json!(b),
        JsValue::Number(n) => json!(n),
        JsValue::Null => Value::Null,
        JsValue::BigInt(n) => return json!({"type":"bigint","unserializableValue":format!("{n}n")}),
        _ => return json!({"type":"object"}),
    };
    let kind = match data {
        Value::String(_) => "string",
        Value::Number(_) => "number",
        Value::Bool(_) => "boolean",
        _ => "object",
    };
    json!({"type":kind,"value":data})
}

struct Target {
    id: String,
    context: String,
    tab: Tab,
    loader: u64,
    history: Vec<Value>,
    current: usize,
    worlds: Vec<String>,
    nodes: BTreeMap<u64, stint_dom::NodeKey>,
    attached: bool,
    serial: u64,
    bindings: std::collections::BTreeSet<String>,
    groups: BTreeMap<String, Vec<String>>,
}
impl Target {
    fn new(
        io: &tokio::runtime::Handle,
        session: Shared,
        id: String,
        context: String,
        url: &str,
    ) -> Result<Self, Error> {
        let mut tab = Tab::new(io, session);
        tab.load(url)?;
        Ok(Self {
            id,
            context,
            tab,
            loader: 0,
            current: 0,
            history: vec![
                json!({"id":1,"url":url,"userTypedURL":url,"title":"","transitionType":"typed"}),
            ],
            nodes: Default::default(),
            worlds: vec![String::new()],
            attached: false,
            serial: 0,
            bindings: Default::default(),
            groups: Default::default(),
        })
    }
    fn info(&self) -> Value {
        json!({"targetId":self.id,"type":"page","title":"","url":self.tab.url,"attached":self.attached,"browserContextId":self.context,"canAccessOpener":false})
    }
    fn loader_id(&self) -> String {
        format!("{}-{}", self.id, self.loader)
    }
    fn frame(&self) -> Value {
        json!({"id":self.id,"loaderId":self.loader_id(),"url":self.tab.url,"domainAndRegistry":"","securityOrigin":self.origin(),"mimeType":"text/html","name":"","secureContextType":"InsecureScheme","crossOriginIsolatedContextType":"NotIsolated","gatedAPIFeatures":[]})
    }
    fn origin(&self) -> String {
        self.tab
            .url
            .split('/')
            .take(3)
            .collect::<Vec<_>>()
            .join("/")
    }
    fn attach(&mut self, s: &mut Socket) -> Result<(), Error> {
        self.attached = true;
        event(
            s,
            &Value::Null,
            "Target.attachedToTarget",
            json!({"sessionId":self.id,"targetInfo":self.info(),"waitingForDebugger":false}),
        )
    }
    fn world(&self, s: &mut Socket, session: &Value, index: usize) -> Result<(), Error> {
        let id = self.loader * 1000 + index as u64 + 1;
        event(
            s,
            session,
            "Runtime.executionContextCreated",
            json!({"context":{"id":id,"uniqueId":format!("{}-{id}",self.id),"origin":self.origin(),"name":self.worlds[index],"auxData":{"isDefault":index==0,"type":if index==0{"default"}else{"isolated"},"frameId":self.id}}}),
        )
    }
    fn navigate(&mut self, s: &mut Socket, session: &Value, url: &str) -> Result<Value, Error> {
        self.open(s, session, Request::new(url, Destination::Document))
    }
    fn visited(&mut self, typed: &str, how: &str) {
        self.history.truncate(self.current + 1);
        self.history.push(json!({"id":self.loader+1,"url":self.tab.url,"userTypedURL":typed,"title":"","transitionType":how}));
        self.current += 1;
    }
    /// Open what the page has submitted, and say on its console why not.
    fn follow(&mut self, s: &mut Socket, session: &Value, by_hand: bool) -> Result<(), Error> {
        match self.tab.submitted(by_hand) {
            Ok(Submitted::Form(request)) => {
                if self.open(s, session, request)?.get("errorText").is_none() {
                    self.visited(&self.tab.url.clone(), "form_submit");
                }
            }
            // The page has been told, as in a browser.
            Ok(Submitted::Nothing | Submitted::Missing(_)) => {}
            Err(why) => {
                let _ = crate::query::evaluate(&self.tab, format!("console.error({})", json!(why)));
            }
        }
        Ok(())
    }
    fn open(&mut self, s: &mut Socket, session: &Value, request: Request) -> Result<Value, Error> {
        let method = if request.is_post() { "POST" } else { "GET" };
        if let Err(e) = self.tab.open(request) {
            return Ok(json!({"frameId":self.id,"errorText":e}));
        }
        self.nodes.clear();
        self.groups.clear();
        self.loader += 1;
        let loader = self.loader_id();
        let url = &self.tab.url;
        let (headers, length) = self.tab.run(|page| {
            let mut headers = BTreeMap::<String, String>::new();
            for (name, value) in page.response_headers() {
                headers
                    .entry(name.clone())
                    .and_modify(|v| {
                        v.push('\n');
                        v.push_str(value)
                    })
                    .or_insert_with(|| value.clone());
            }
            (headers, page.response_body().map_or(0, <[u8]>::len))
        })?;
        let mime = headers
            .get("content-type")
            .and_then(|s| s.split(';').next())
            .unwrap_or("text/html");
        let time = start_time();
        event(
            s,
            session,
            "Page.frameStartedLoading",
            json!({"frameId":self.id}),
        )?;
        event(
            s,
            session,
            "Network.requestWillBeSent",
            json!({"frameId":self.id,"loaderId":loader,"requestId":loader,"timestamp":time,"wallTime":std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs_f64(),"type":"Document","documentURL":url,"request":{"url":url,"method":method,"headers":{},"initialPriority":"VeryHigh","referrerPolicy":"no-referrer"},"initiator":{"type":"other"}}),
        )?;
        event(
            s,
            session,
            "Network.responseReceived",
            json!({"frameId":self.id,"loaderId":loader,"requestId":loader,"timestamp":time,"type":"Document","hasExtraInfo":false,"response":{"url":url,"status":self.tab.status,"statusText":"","headers":headers,"mimeType":mime,"connectionReused":false,"connectionId":0,"encodedDataLength":0,"securityState":"unknown"}}),
        )?;
        event(s, session, "Runtime.executionContextsCleared", json!({}))?;
        event(
            s,
            session,
            "Page.lifecycleEvent",
            json!({"frameId":self.id,"loaderId":loader,"name":"init","timestamp":time}),
        )?;
        event(
            s,
            session,
            "Page.frameNavigated",
            json!({"frame":self.frame(),"type":"Navigation"}),
        )?;
        if self.attached {
            event(
                s,
                &Value::Null,
                "Target.targetInfoChanged",
                json!({"targetInfo":self.info()}),
            )?;
        }
        for i in 0..self.worlds.len() {
            self.world(s, session, i)?;
        }
        event(
            s,
            session,
            "Network.loadingFinished",
            json!({"timestamp":time,"requestId":loader,"encodedDataLength":length}),
        )?;
        for name in ["DOMContentLoaded", "load"] {
            event(
                s,
                session,
                "Page.lifecycleEvent",
                json!({"frameId":self.id,"loaderId":loader,"name":name,"timestamp":time}),
            )?;
            event(
                s,
                session,
                if name == "load" {
                    "Page.loadEventFired"
                } else {
                    "Page.domContentEventFired"
                },
                json!({"timestamp":time}),
            )?;
        }
        event(
            s,
            session,
            "Page.frameStoppedLoading",
            json!({"frameId":self.id}),
        )?;
        Ok(json!({"frameId":self.id,"loaderId":loader}))
    }
    fn evaluate(&mut self, p: &Value) -> Result<Value, Error> {
        let mut ids = vec![];
        let mut arg = |a: &Value| {
            if let Some(id) = a["objectId"].as_str() {
                ids.push(id.to_owned());
                format!("refs[{}]", ids.len() - 1)
            } else if let Some(v) = a.get("value") {
                format!("JSON.parse({})", json!(v.to_string()))
            } else if let Some(v) = a["unserializableValue"].as_str() {
                v.to_owned()
            } else {
                "undefined".into()
            }
        };
        let (source, handles) = if let Some(f) = p["functionDeclaration"].as_str() {
            let receiver = if p["objectId"].is_string() {
                arg(p)
            } else {
                "globalThis".into()
            };
            let args = p["arguments"]
                .as_array()
                .into_iter()
                .flatten()
                .map(arg)
                .collect::<Vec<_>>()
                .join(",");
            (
                format!("((...refs)=>({f}\n).apply({receiver},[{args}]))"),
                Some(ids),
            )
        } else {
            (p["expression"].as_str().unwrap_or("").to_owned(), None)
        };
        let by_value = p["returnByValue"] == true;
        let wait = p["awaitPromise"] == true;
        self.serial += 1;
        let id = format!("{}:{}", self.loader_id(), self.serial);
        let retain = (!by_value).then(|| id.clone());
        match self.tab.run(move |page| {
            page.call(
                &source,
                handles.as_deref(),
                wait,
                by_value,
                retain.as_deref(),
            )
        })? {
            Ok(v) => {
                let result = match v {
                    JsValue::Object(kind) => {
                        let handle = id.clone();
                        if let Some((key, _, name)) = self.tab.run(move |p| p.describe(&handle))? {
                            self.nodes.insert(u64::from(key.index) + 1, key);
                            json!({"type":"object","subtype":"node","objectId":id,"description":name})
                        } else if matches!(kind, stint_js::convert::ObjectKind::Array(_)) {
                            json!({"type":"object","subtype":"array","objectId":id,"className":"Array"})
                        } else {
                            json!({"type":"object","objectId":id,"className":"Object","description":"Object"})
                        }
                    }
                    JsValue::Function(_) => {
                        json!({"type":"function","objectId":id,"className":"Function"})
                    }
                    JsValue::Null => json!({"type":"object","subtype":"null","value":null}),
                    _ => remote(v, by_value),
                };
                if let Some(handle) = result["objectId"].as_str()
                    && let Some(group) = p["objectGroup"].as_str()
                {
                    self.groups
                        .entry(group.to_owned())
                        .or_default()
                        .push(handle.to_owned());
                }
                Ok(json!({"result":result}))
            }
            Err(e) => {
                let message = e.describe();
                if std::env::var_os("STINT_CDP_TRACE").is_some() {
                    eprintln!("evaluation error {message} {:?}", e.stack)
                }
                Ok(
                    json!({"result":{"type":"undefined"},"exceptionDetails":{"exceptionId":1,"text":message,"exception":{"type":"object","subtype":"error","description":message},"lineNumber":0,"columnNumber":0}}),
                )
            }
        }
    }
}

fn send_to(socket: &mut Socket, session: &Value, mut data: Value) -> Result<(), Error> {
    if session.is_string() {
        data["sessionId"] = session.clone();
    }
    send(socket, data)
}
fn event(s: &mut Socket, session: &Value, method: &str, params: Value) -> Result<(), Error> {
    send_to(s, session, json!({"method":method,"params":params}))
}
fn close(s: &mut Socket, target: Target) -> Result<(), Error> {
    if target.attached {
        event(
            s,
            &Value::Null,
            "Target.detachedFromTarget",
            json!({"sessionId":target.id,"targetId":target.id}),
        )?;
    }
    event(
        s,
        &Value::Null,
        "Target.targetDestroyed",
        json!({"targetId":target.id}),
    )
}
fn commands(s: &mut Socket, io: &tokio::runtime::Handle) -> Result<(), Error> {
    let session = Shared::default();
    let mut targets = BTreeMap::from([(
        "1".to_owned(),
        Target::new(
            io,
            session.new_tab(),
            "1".into(),
            "default".into(),
            "about:blank",
        )?,
    )]);
    let mut contexts = BTreeMap::from([("default".to_owned(), session)]);
    let (mut discover, mut auto, mut sequence) = (false, false, 1);
    let trace = std::env::var_os("STINT_CDP_TRACE").is_some();
    loop {
        let msg: Value = match s.read()? {
            Message::Text(text) => serde_json::from_str(&text)?,
            Message::Close(_) => {
                let _ = s.flush();
                return Ok(());
            }
            _ => continue,
        };
        let id = &msg["id"];
        let session = &msg["sessionId"];
        let p = &msg["params"];
        let method = msg["method"].as_str().unwrap_or("");
        let key = p["targetId"].as_str().or(session.as_str()).unwrap_or("1");
        let context = p["browserContextId"].as_str().unwrap_or("default");
        if trace {
            eprintln!("{session} {id} {method}")
        }
        let result = match method {
            "Browser.getVersion" => {
                json!({"protocolVersion":"1.3","product":concat!("Stint/", env!("CARGO_PKG_VERSION")),"revision":"","userAgent":"Stint Headless","jsVersion":stint_js::Engine::v8_version()})
            }
            "Target.getBrowserContexts" => {
                json!({"browserContextIds":contexts.keys().filter(|k|*k!="default").collect::<Vec<_>>()})
            }
            "Target.createBrowserContext" => {
                sequence += 1;
                let context = format!("context-{sequence}");
                contexts.insert(context.clone(), Shared::default());
                json!({"browserContextId":context})
            }
            "Target.disposeBrowserContext" if context != "default" => {
                contexts.remove(context);
                for key in targets
                    .values()
                    .filter(|t| t.context == context)
                    .map(|t| t.id.clone())
                    .collect::<Vec<_>>()
                {
                    close(s, targets.remove(&key).unwrap())?;
                }
                json!({})
            }
            "Target.getTargets" => {
                json!({"targetInfos":targets.values().map(Target::info).collect::<Vec<_>>()})
            }
            "Target.getTargetInfo" if session.is_null() && p["targetId"].is_null() => {
                json!({"targetInfo":{"type":"browser","targetId":"browser","title":"Stint","url":"","attached":true}})
            }
            "Target.setDiscoverTargets" => {
                discover = p["discover"] == true;
                if discover {
                    for t in targets.values() {
                        event(
                            s,
                            session,
                            "Target.targetCreated",
                            json!({"targetInfo":t.info()}),
                        )?
                    }
                }
                json!({})
            }
            "Target.setAutoAttach" => {
                if session.is_null() {
                    auto = p["autoAttach"] == true;
                    if auto {
                        for t in targets.values_mut().filter(|t| !t.attached) {
                            t.attach(s)?;
                        }
                    }
                }
                json!({})
            }
            "Target.createTarget" if contexts.contains_key(context) && targets.len() < 32 => {
                sequence += 1;
                let key = sequence.to_string();
                let url = p["url"]
                    .as_str()
                    .filter(|v| !v.is_empty())
                    .unwrap_or("about:blank");
                let mut t = Target::new(
                    io,
                    contexts[context].new_tab(),
                    key.clone(),
                    context.into(),
                    url,
                )?;
                if discover {
                    event(
                        s,
                        session,
                        "Target.targetCreated",
                        json!({"targetInfo":t.info()}),
                    )?
                }
                if auto {
                    t.attach(s)?;
                }
                targets.insert(key.clone(), t);
                json!({"targetId":key})
            }
            "Target.closeTarget" | "Page.close" => {
                let closed = targets.remove(key);
                let success = closed.is_some();
                if let Some(t) = closed {
                    close(s, t)?;
                }
                json!({"success":success})
            }
            "Browser.close" => {
                send_to(s, session, json!({"id":id,"result":{}}))?;
                return Ok(());
            }
            "Browser.setWindowBounds" | "Browser.setDownloadBehavior" => json!({}),
            "Browser.getWindowForTarget" => {
                json!({"windowId":1,"bounds":{"windowState":"normal","width":1280,"height":720,"left":0,"top":0}})
            }
            _ => {
                let Some(t) = targets.get_mut(key) else {
                    send_to(
                        s,
                        session,
                        json!({"id":id,"error":{"code":-32000,"message":"No such target"}}),
                    )?;
                    continue;
                };
                match method {
                    "Target.getTargetInfo" => json!({"targetInfo":t.info()}),
                    "Target.attachToTarget" => {
                        t.attach(s)?;
                        json!({"sessionId":key})
                    }
                    "Network.getResponseBody" if p["requestId"] == t.loader_id() => {
                        use base64::Engine;
                        t.tab.run(|page| {
                            let body=page.response_body().unwrap_or_default();
                            match std::str::from_utf8(body){
                                Ok(text)=>json!({"body":text,"base64Encoded":false}),
                                Err(_)=>json!({"body":base64::engine::general_purpose::STANDARD.encode(body),"base64Encoded":true})
                            }
                        })?
                    }
                    "Page.getFrameTree" => json!({"frameTree":{"frame":t.frame()}}),
                    "Page.getResourceTree"=>json!({"frameTree":{"frame":t.frame(),"resources":[]}}),
                    "Page.getResourceContent" if p["url"]==t.tab.url && p["frameId"]==t.id => {
                        use base64::Engine;
                        t.tab.run(|page|{
                            let data=page.response_body().unwrap_or_default();
                            match std::str::from_utf8(data) {
                                Ok(text)=>json!({"content":text,"base64Encoded":false}),
                                Err(_)=>json!({"content":base64::engine::general_purpose::STANDARD.encode(data),"base64Encoded":true})
                            }
                        })?
                    }
                    "Page.getNavigationHistory"=>json!({"currentIndex":t.current,"entries":t.history}),
                    "Page.resetNavigationHistory"=>{
                        t.history=vec![t.history[t.current].clone()];
                        t.current=0;
                        json!({})
                    }
                    "Page.navigateToHistoryEntry"=>{
                        let Some(index)=t.history.iter().position(|v|v["id"]==p["entryId"]) else {
                            send_to(s,session,json!({"id":id,"error":{"code":-32000,"message":"Unknown history entry"}}))?;
                            continue;
                        };
                        let url=t.history[index]["url"].as_str().unwrap_or_default().to_owned();
                        let result=t.navigate(s,session,&url)?;
                        if let Some(message)=result.get("errorText"){
                            send_to(s,session,json!({"id":id,"error":{"code":-32000,"message":message}}))?;
                            continue;
                        }
                        t.current=index;
                        json!({})
                    }
                    "Page.navigate" | "Page.reload" => {
                        let url = p["url"].as_str().unwrap_or(&t.tab.url).to_string();
                        let result=t.navigate(s, session, &url)?;
                        if method=="Page.navigate" && result.get("errorText").is_none(){
                            t.visited(&url, "typed");
                        }
                        result
                    }
                    "DOMStorage.getDOMStorageItems"|"DOMStorage.setDOMStorageItem"|"DOMStorage.removeDOMStorageItem"|"DOMStorage.clear"=>{
                        match t.storage(method,p) {
                            Ok(value)=>value,
                            Err(message)=>{send_to(s,session,json!({"id":id,"error":{"code":-32000,"message":message}}))?;continue;}
                        }
                    }
                    "Storage.getStorageKeyForFrame" if p["frameId"]==t.id=> json!({"storageKey":format!("{}/",t.origin())}),
                    "Runtime.enable" => {
                        t.world(s, session, 0)?;
                        json!({})
                    }
                    "Page.createIsolatedWorld" | "Page.addScriptToEvaluateOnNewDocument" => {
                        let name = p["worldName"].as_str().unwrap_or("");
                        let index = t.worlds.iter().position(|w| w == name).unwrap_or_else(|| {
                            t.worlds.push(name.to_owned());
                            t.worlds.len() - 1
                        });
                        if method == "Page.createIsolatedWorld" {
                            t.world(s, session, index)?;
                            json!({"executionContextId":t.loader*1000+index as u64+1})
                        } else {
                            t.serial += 1;
                            if let Some(source) = p["source"].as_str().filter(|s| !s.is_empty()) {
                                t.tab.scripts.insert(t.serial, source.to_owned());
                            }
                            json!({"identifier":t.serial.to_string()})
                        }
                    }
                    "Runtime.evaluate" | "Runtime.callFunctionOn" => {
                        // The script's answer comes from the page it ran in,
                        // before a form it sent replaces that page.
                        let result = t.evaluate(p)?;
                        t.emit_bindings(s, session)?;
                        send_to(s, session, json!({"id":id,"result":result}))?;
                        t.follow(s, session, false)?;
                        continue;
                    }
                    "Page.removeScriptToEvaluateOnNewDocument" => {
                        if let Some(n) = p["identifier"].as_str().and_then(|id| id.parse().ok()).filter(|n|*n!=0) {
                            t.tab.scripts.remove(&n);
                        }
                        json!({})
                    }
                    "Emulation.clearDeviceMetricsOverride" | "Emulation.setDeviceMetricsOverride" => {
                        let size = (
                            p["width"].as_u64().unwrap_or(1280).clamp(1, 8192) as u32,
                            p["height"].as_u64().unwrap_or(720).clamp(1, 8192) as u32,
                        );
                        t.tab.size = size;
                        t.tab.run(move |page| page.resize(size))?;
                        json!({})
                    }
                    "Input.dispatchMouseEvent" | "Input.dispatchKeyEvent" | "Input.insertText" => {
                        let source = format!("__stintInput({p})");
                        if let Err(message) = crate::query::evaluate(&t.tab, source) {
                            send_to(
                                s,
                                session,
                                json!({"id":id,"error":{"code":-32000,"message":message}}),
                            )?;
                            continue;
                        }
                        t.follow(s, session, true)?;
                        json!({})
                    }
                    "Page.getLayoutMetrics" => {
                        let (w, h) = t.tab.size;
                        let viewport = json!({"pageX":0,"pageY":0,"offsetX":0,"offsetY":0,"scale":1,"clientWidth":w,"clientHeight":h});
                        let content = json!({"x":0,"y":0,"width":w,"height":h});
                        json!({"layoutViewport":viewport,"visualViewport":viewport,"cssLayoutViewport":viewport,"cssVisualViewport":viewport,"contentSize":content,"cssContentSize":content})
                    }
                    "DOM.getContentQuads" | "DOM.getBoxModel" => {
                        let key=t.node_key(p).ok();
                        let result=t.tab.run(move|page|{
                            let id="cdp:geometry";
                            page.resolve(key?,id)?;
                            let value=page.call("(el=>{const r=el.getBoundingClientRect();return [r.left,r.top,r.right,r.top,r.right,r.bottom,r.left,r.bottom]})",Some(&[id.to_string()]),false,true,None);
                            page.release(id);
                            value.ok()
                        })?;
                        let Some(JsValue::String(data)) = result else {
                            send_to(
                                s,
                                session,
                                json!({"id":id,"error":{"code":-32000,"message":"Unknown element"}}),
                            )?;
                            continue;
                        };
                        let q: Vec<f64> = serde_json::from_str(&data)?;
                        if q.len() != 8 {
                            return Err("Invalid geometry".into());
                        }
                        if method == "DOM.getContentQuads" {
                            json!({"quads":[q]})
                        } else {
                            json!({"model":{"content":q,"border":q,"padding":q,"margin":q,"width":q[2]-q[0],"height":q[5]-q[1]}})
                        }
                    }
                    "DOM.scrollIntoViewIfNeeded" => json!({}),
                    "Page.captureScreenshot" | "Page.printToPDF" => {
                        let kind = if method == "Page.printToPDF" {
                            "pdf"
                        } else {
                            p["format"].as_str().unwrap_or("png")
                        };
                        match crate::render::snapshot(&t.tab, kind, true, t.tab.size, false) {
                            Ok(bytes) => json!({"data":String::from_utf8(bytes)?}),
                            Err(message) => {
                                send_to(
                                    s,
                                    session,
                                    json!({"id":id,"error":{"code":-32000,"message":message}}),
                                )?;
                                continue;
                            }
                        }
                    }
                    "Runtime.addBinding"|"Runtime.removeBinding"=>match t.binding(p,method=="Runtime.addBinding"){
                        Ok(data)=>data,
                        Err(message)=>{send_to(s,session,json!({"id":id,"error":{"code":-32602,"message":message}}))?;continue;}
                    },
                    "Runtime.getProperties"=>t.properties(p)?,
                    "Runtime.awaitPromise"=>t.evaluate(&json!({"objectId":p["promiseObjectId"],"functionDeclaration":"function(){return this}","awaitPromise":true,"returnByValue":p["returnByValue"]}))?,
                    "Runtime.releaseObjectGroup"=>{
                        if let Some(ids)=p["objectGroup"].as_str().and_then(|group|t.groups.remove(group)){
                            t.tab.run(move|page|for id in ids{page.release(&id)})?;
                        }
                        json!({})
                    }
                    "Runtime.releaseObject" => {
                        let id = p["objectId"].as_str().unwrap_or("").to_owned();
                        t.tab.run(move |page| page.release(&id))?;
                        json!({})
                    }
                    "DOM.describeNode" | "DOM.getDocument" | "DOM.requestNode" | "DOM.requestChildNodes" |
                    "DOM.querySelector" | "DOM.querySelectorAll" | "DOM.getAttributes" | "DOM.getOuterHTML" |
                    "DOM.focus" | "DOM.setAttributeValue" | "DOM.removeAttribute" | "DOM.setNodeValue" | "DOM.removeNode" => {
                        match t.dom(method,p) {
                            Ok(data) if method=="DOM.requestChildNodes"=>{
                                event(s,session,"DOM.setChildNodes",json!({"parentId":p["nodeId"],"nodes":data["node"]["children"]}))?;
                                json!({})
                            }
                            Ok(data)=>data,
                            Err(message)=>{send_to(s,session,json!({"id":id,"error":{"code":-32000,"message":message}}))?;continue;}
                        }
                    }
                    "DOM.resolveNode" => {
                        let n = p["backendNodeId"]
                            .as_u64()
                            .or_else(|| p["nodeId"].as_u64())
                            .unwrap_or(0);
                        t.serial += 1;
                        let handle = format!("{}:{}", t.loader_id(), t.serial);
                        let new_id = handle.clone();
                        if let Ok(key) = t.node_key(&json!({"nodeId":n}))
                            && t.tab.run(move |page| page.resolve(key, &new_id))?.is_some()
                        {
                            json!({"object":{"type":"object","subtype":"node","objectId":handle}})
                        } else {
                            send_to(
                                s,
                                session,
                                json!({"id":id,"error":{"code":-32000,"message":"Unknown node"}}),
                            )?;
                            continue;
                        }
                    }
                    "Page.setFontFamilies"
                    | "DOMStorage.enable" | "DOMStorage.disable"
                    | "Inspector.enable"
                    | "Audits.enable"
                    | "Performance.enable"
                    | "WebMCP.enable"
                    | "DOM.enable"
                    | "Page.enable"
                    | "Page.setLifecycleEventsEnabled"
                    | "Log.enable"
                    | "Network.enable"
                    | "Runtime.runIfWaitingForDebugger"
                    | "Page.bringToFront"
                    | "Target.activateTarget"
                    | "Emulation.setFocusEmulationEnabled"
                    | "Emulation.setTouchEmulationEnabled"
                    | "Emulation.setEmulatedMedia"
                    | "Emulation.setLocaleOverride"
                    | "Runtime.disable" => json!({}),
                    _ => {
                        if trace {
                            eprintln!("unsupported {method}")
                        }
                        send_to(
                            s,
                            session,
                            json!({"id":id,"error":{"code":-32601,"message":format!("Unsupported command {method}")}}),
                        )?;
                        continue;
                    }
                }
            }
        };
        if let Some(t) = targets.get(key) {
            t.emit_bindings(s, session)?;
        }
        send_to(s, session, json!({"id":id,"result":result}))?;
    }
}
