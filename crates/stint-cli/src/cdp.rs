//! Local DevTools endpoint. Each socket owns an isolated browser.
//! No server threads or listeners exist in the normal fetch command.
mod dom;
mod frames;
mod network;
mod runtime;
mod wire;
use crate::door::{Caller, Door};
use crate::tab::Tab;
use crate::tab::{File, Followed, Shared, Submitted};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError, atomic::Ordering, mpsc};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    process::ExitCode,
    time::Duration,
};
use stint_js::JsValue;
use stint_net::{Destination, Request};
use tungstenite::{Message, WebSocket, protocol::Role};
use wire::{Held, Said, Socket, Wire};

type Error = Box<dyn std::error::Error>;

pub fn serve(listener: TcpListener, door: &Door) -> ExitCode {
    let addr = listener.local_addr().unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    eprintln!("DevTools listening on ws://{addr}/devtools/page/1");
    for stream in listener.incoming().flatten() {
        let (io, door) = (runtime.handle().clone(), door.clone());
        std::thread::spawn(move || {
            if let Err(e) = connect(stream, &io, &door) {
                eprintln!("stint cdp: {e}");
            }
        });
    }
    ExitCode::SUCCESS
}

/// What a client asks for as it comes, and who it is.
struct Opening {
    path: String,
    host: Option<String>,
    page: bool,
    authorization: Option<String>,
    token: Option<String>,
    socket: bool,
}

impl Opening {
    /// Look at the head of a request, and leave it to be read. Nothing if
    /// there is none in good time.
    fn peek(stream: &TcpStream) -> Result<Option<(Self, usize)>, Error> {
        let mut head = [0; 8192];
        let started = std::time::Instant::now();
        let end = loop {
            let n = stream.peek(&mut head)?;
            if n == 0 {
                return Ok(None);
            }
            if let Some(end) = head[..n].windows(4).position(|w| w == b"\r\n\r\n") {
                break end + 4;
            }
            // Don't wait forever on a head without an end.
            if n == head.len() || started.elapsed() > Duration::from_secs(5) {
                return Ok(None);
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        let mut headers = [httparse::EMPTY_HEADER; 64];
        let mut request = httparse::Request::new(&mut headers);
        request.parse(&head[..end])?;
        let header = |name: &str| {
            let mut headers = request.headers.iter();
            let found = headers.find(|header| header.name.eq_ignore_ascii_case(name))?;
            Some(String::from_utf8_lossy(found.value).into_owned())
        };
        let (path, asked) = {
            let path = request.path.unwrap_or("");
            path.split_once('?').unwrap_or((path, ""))
        };
        let token = url::form_urlencoded::parse(asked.as_bytes())
            .find(|(name, _)| name == "token")
            .map(|(_, token)| token.into_owned());
        let opening = Self {
            path: path.to_owned(),
            host: header("host"),
            page: header("origin").is_some(),
            authorization: header("authorization"),
            token,
            socket: header("upgrade").is_some(),
        };
        Ok(Some((opening, end)))
    }
}

fn connect(mut stream: TcpStream, io: &tokio::runtime::Handle, door: &Door) -> Result<(), Error> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    let Some((opening, end)) = Opening::peek(&stream)? else {
        return Ok(());
    };
    let caller = Caller {
        host: opening.host.as_deref(),
        page: opening.page,
        authorization: opening.authorization.as_deref(),
        token: opening.token.as_deref(),
    };
    let admitted = door.admits(&caller, stream.local_addr()?);
    if admitted.is_err() || !opening.socket {
        stream.read_exact(&mut vec![0; end])?;
        let host = opening.host.unwrap_or_default();
        let mut ws = format!("ws://{host}/devtools/page/1");
        // Who came with a token in the address comes back with it.
        if let Some(token) = &opening.token {
            let token: String = url::form_urlencoded::byte_serialize(token.as_bytes()).collect();
            ws.push_str(&format!("?token={token}"));
        }
        let (status, answer) = match (admitted, opening.path.trim_end_matches('/')) {
            (Err(401), _) => (
                "401 Unauthorized",
                json!({"error":"Send the token this server was started with, as Authorization: Bearer or ?token="}),
            ),
            (Err(_), _) => ("403 Forbidden", Value::Null),
            (Ok(()), "/json/version") => (
                "200 OK",
                json!({"Browser":concat!("Stint/", env!("CARGO_PKG_VERSION")),"User-Agent":stint_net::HONEST_USER_AGENT,"V8-Version":stint_js::Engine::v8_version(),"Protocol-Version":"1.3","webSocketDebuggerUrl":ws}),
            ),
            (Ok(()), "/json" | "/json/list") => (
                "200 OK",
                json!([{"id":"1","type":"page","url":"about:blank","title":"","webSocketDebuggerUrl":ws}]),
            ),
            _ => ("404 Not Found", Value::Null),
        };
        let answer = answer.to_string();
        write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
            answer.len()
        )?;
        return Ok(());
    }
    if !matches!(opening.path.as_str(), "/" | "/devtools/page/1" | "/session") {
        return Ok(());
    }
    let mut socket = tungstenite::accept(stream).map_err(|e| e.to_string())?;
    socket
        .get_ref()
        .set_read_timeout(Some(Duration::from_secs(300)))?;
    if opening.path == "/session" {
        return crate::bidi::commands(&mut socket, io);
    }
    commands(socket, io, door)
}

fn start_time() -> f64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_secs_f64()
}

fn send(socket: &Socket, data: Value) -> Result<(), Error> {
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

/// A script that was run, and who asked for what comes of it.
struct Wait {
    /// What the page knows it by.
    key: String,
    /// The command, by its number and its session.
    id: Value,
    session: Value,
    by_value: bool,
    wait: bool,
    group: Option<String>,
}

struct Target {
    id: String,
    context: String,
    tab: Tab,
    loader: u64,
    history: Vec<Value>,
    current: usize,
    /// The nodes the client was told of, each with its document's number.
    nodes: BTreeMap<u64, (u64, stint_dom::NodeKey)>,
    attached: bool,
    serial: u64,
    wire: Arc<Wire>,
    /// Scripts whose results the client waits for.
    waits: Vec<Wait>,
    groups: BTreeMap<String, Vec<String>>,
    /// What the client reads bit by bit, and how far it has come.
    streams: BTreeMap<String, (Vec<u8>, usize)>,
    /// Whether pictures leave out the white behind the page.
    transparent: bool,
    /// The target whose page opened this one.
    opener: Option<String>,
}
impl Target {
    fn new(
        io: &tokio::runtime::Handle,
        session: Shared,
        id: String,
        context: String,
        url: &str,
        wire: Arc<Wire>,
    ) -> Result<Self, Error> {
        let mut tab = Tab::new(io, session);
        tab.watch = Some(wire.clone());
        let after = wire.clone();
        tab.after = Some(Arc::new(move |page, done| after.after(page, done)));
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
            attached: false,
            serial: 0,
            wire,
            waits: Vec::new(),
            groups: Default::default(),
            streams: Default::default(),
            transparent: false,
            opener: None,
        })
    }
    fn info(&self) -> Value {
        let mut info = json!({"targetId":self.id,"type":"page","title":"","url":self.tab.url,"attached":self.attached,"browserContextId":self.context,"canAccessOpener":false});
        if let Some(opener) = &self.opener {
            info["openerId"] = json!(opener);
        }
        info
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
    fn attach(&mut self, s: &Socket) -> Result<(), Error> {
        self.attached = true;
        self.wire.attach(json!(self.id));
        event(
            s,
            &Value::Null,
            "Target.attachedToTarget",
            json!({"sessionId":self.id,"targetInfo":self.info(),"waitingForDebugger":false}),
        )
    }
    fn world(&self, s: &Socket, session: &Value, index: usize) -> Result<(), Error> {
        let id = frames::context(self.loader, 0, index);
        let name = wire::lock(&self.wire.worlds)[index].clone();
        event(
            s,
            session,
            "Runtime.executionContextCreated",
            json!({"context":{"id":id,"uniqueId":format!("{}-{id}",self.id),"origin":self.origin(),"name":name,"auxData":{"isDefault":index==0,"type":if index==0{"default"}else{"isolated"},"frameId":self.id}}}),
        )
    }
    fn navigate(&mut self, s: &Socket, session: &Value, url: &str) -> Result<Value, Error> {
        self.open(s, session, Request::new(url, Destination::Document), None)
    }
    fn visited(&mut self, typed: &str, how: &str) {
        self.history.truncate(self.current + 1);
        self.history.push(json!({"id":self.loader+1,"url":self.tab.url,"userTypedURL":typed,"title":"","transitionType":how}));
        self.current += 1;
    }
    /// Answer a command with what came of its script. That comes from the
    /// page it ran in, before a form it sent replaces that page.
    fn answer(
        &mut self,
        s: &Socket,
        id: &Value,
        session: &Value,
        begun: Result<Wait, stint_js::JsError>,
    ) -> Result<(), Error> {
        let result = self.end(begun)?;
        tell_end(s, session, id, result)?;
        self.follow(s, session, false)
    }
    /// Go where the page wants to, once those are answered whose scripts were
    /// done by then: the one that said so may be one of them.
    fn leave(&mut self, s: &Socket) -> Result<(), Error> {
        for wait in std::mem::take(&mut self.waits) {
            let key = wait.key.clone();
            if self.tab.run(move |page| page.settled(&key))? {
                let (id, session) = (wait.id.clone(), wait.session.clone());
                let result = self.end(Ok(wait))?;
                tell_end(s, &session, &id, result)?;
            } else {
                self.waits.push(wait);
            }
        }
        let session = match self.attached {
            true => json!(self.id),
            false => Value::Null,
        };
        self.follow(s, &session, false)
    }
    /// Tell who waits for a script that it has gone with its page.
    fn abandon(&mut self, s: &Socket) -> Result<(), Error> {
        for wait in self.waits.drain(..) {
            tell_end(s, &wait.session, &wait.id, Value::Null)?;
        }
        Ok(())
    }
    /// Open what the page has submitted, and say on its console why not.
    fn follow(&mut self, s: &Socket, session: &Value, by_hand: bool) -> Result<(), Error> {
        self.tab.run(|page| page.hold_frames(false))?;
        match self.tab.submitted(by_hand) {
            Ok(Submitted::Form(request)) => {
                if self
                    .open(s, session, request, None)?
                    .get("errorText")
                    .is_none()
                {
                    self.visited(&self.tab.url.clone(), "form_submit");
                }
            }
            Ok(Submitted::Save(request, name)) => {
                self.open(s, session, request, Some(name))?;
            }
            // The page has been told, as in a browser.
            Ok(Submitted::Nothing | Submitted::Missing(_)) => {}
            Err(why) => {
                let _ = crate::query::evaluate(&self.tab, format!("console.error({})", json!(why)));
            }
        }
        Ok(())
    }
    fn open(
        &mut self,
        s: &Socket,
        session: &Value,
        request: Request,
        save: Option<String>,
    ) -> Result<Value, Error> {
        let method = if request.is_post() { "POST" } else { "GET" };
        self.wire
            .event("Page.frameStartedLoading", json!({"frameId":self.id}));
        let number = self.wire.load(save.is_some());
        let landed = self.tab.fetch(request, save);
        let loader = format!("{}-{number}", self.id);
        if matches!(landed, Ok(Followed::Saved)) {
            // The page before it stays as it was.
            self.wire.stay(self.loader);
            self.wire
                .event("Page.frameStoppedLoading", json!({"frameId":self.id}));
            return Ok(json!({"frameId":self.id,"loaderId":loader,"errorText":"net::ERR_ABORTED"}));
        }
        self.abandon(s)?;
        if let Err(e) = landed {
            // What was there is gone. The page stays one to work with.
            self.nodes.clear();
            self.groups.clear();
            self.wire.forget_frames();
            self.tab.load("about:blank")?;
            self.wire.show(self.loader);
            self.wire
                .event("Page.frameStoppedLoading", json!({"frameId":self.id}));
            return Ok(json!({"frameId":self.id,"loaderId":loader,"errorText":e}));
        }
        self.nodes.clear();
        self.groups.clear();
        self.loader = number;
        let loader = self.loader_id();
        let url = &self.tab.url;
        let (headers, length) = self.tab.run(|page| {
            (
                wire::header_map(page.response_headers()),
                page.response_body().map_or(0, <[u8]>::len),
            )
        })?;
        // A document that no request brought, such as one a service worker
        // answered for, is told of here.
        let unsaid = !self.wire.asked() && url != "about:blank";
        let mime = headers
            .get("content-type")
            .and_then(Value::as_str)
            .and_then(|s| s.split(';').next())
            .unwrap_or("text/html");
        let time = start_time();
        if unsaid {
            self.wire.event(
                "Network.requestWillBeSent",
                json!({"frameId":self.id,"loaderId":loader,"requestId":loader,"timestamp":time,"wallTime":std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs_f64(),"type":"Document","documentURL":url,"request":{"url":url,"method":method,"headers":{},"initialPriority":"VeryHigh","referrerPolicy":"no-referrer"},"initiator":{"type":"other"}}),
            );
            self.wire.event(
                "Network.responseReceived",
                json!({"frameId":self.id,"loaderId":loader,"requestId":loader,"timestamp":time,"type":"Document","hasExtraInfo":false,"response":{"url":url,"status":self.tab.status,"statusText":"","headers":headers,"mimeType":mime,"connectionReused":false,"connectionId":0,"encodedDataLength":0,"securityState":"unknown"}}),
            );
        }
        self.wire
            .event("Runtime.executionContextsCleared", json!({}));
        self.wire.event(
            "Page.lifecycleEvent",
            json!({"frameId":self.id,"loaderId":loader,"name":"init","timestamp":time}),
        );
        self.wire.event(
            "Page.frameNavigated",
            json!({"frame":self.frame(),"type":"Navigation"}),
        );
        if self.attached {
            event(
                s,
                &Value::Null,
                "Target.targetInfoChanged",
                json!({"targetInfo":self.info()}),
            )?;
        }
        let worlds = wire::lock(&self.wire.worlds).len();
        for i in 0..worlds {
            self.world(s, session, i)?;
        }
        let wire = self.wire.clone();
        wire.shown.store(self.loader, Ordering::SeqCst);
        self.tab.run(move |page| {
            wire.forget_frames();
            wire.tell_frames(page);
        })?;
        if unsaid {
            self.wire.event(
                "Network.loadingFinished",
                json!({"timestamp":time,"requestId":loader,"encodedDataLength":length}),
            );
        }
        for name in ["DOMContentLoaded", "load"] {
            self.wire.event(
                "Page.lifecycleEvent",
                json!({"frameId":self.id,"loaderId":loader,"name":name,"timestamp":time}),
            );
            self.wire.event(
                if name == "load" {
                    "Page.loadEventFired"
                } else {
                    "Page.domContentEventFired"
                },
                json!({"timestamp":time}),
            );
        }
        self.wire
            .event("Page.frameStoppedLoading", json!({"frameId":self.id}));
        // Now it can be told what the page has said so far.
        self.wire.show(self.loader);
        self.tab.run(|_| ())?;
        Ok(json!({"frameId":self.id,"loaderId":loader}))
    }
    /// Run a script, or call a function, and wait for what comes of it.
    fn evaluate(&mut self, p: &Value) -> Result<Value, Error> {
        let begun = self.begin(p, &Value::Null, &Value::Null)?;
        let done = self.end(begun);
        self.tab.run(|page| page.hold_frames(false))?;
        done
    }
    /// Run a script, or call a function, whose result is asked for later.
    fn begin(
        &mut self,
        p: &Value,
        command: &Value,
        session: &Value,
    ) -> Result<Result<Wait, stint_js::JsError>, Error> {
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
        let document = self.whose(p)?;
        let id = frames::handle(&self.loader_id(), self.serial, document);
        let begun = Wait {
            key: id.clone(),
            id: command.clone(),
            session: session.clone(),
            by_value,
            wait,
            group: p["objectGroup"].as_str().map(str::to_owned),
        };
        let ran = self.on(document, move |page| {
            if document != 0 {
                frames::fitted(page);
            }
            page.begin(&id, &source, handles.as_deref(), wait)
        })?;
        Ok(ran.map(|()| begun))
    }
    /// What came of a script. Nothing, if its document has gone.
    fn end(&mut self, begun: Result<Wait, stint_js::JsError>) -> Result<Value, Error> {
        let begun = match begun {
            Ok(begun) => begun,
            Err(e) => return Ok(exception(&e)),
        };
        let Wait {
            key: id,
            by_value,
            wait,
            group,
            ..
        } = begun;
        let document = frames::of_handle(&id);
        let key = id.clone();
        match self.tab.run(move |page| {
            let retain = (!by_value).then_some(&*key);
            // Until the client has been told.
            page.hold_frames(document != 0);
            page.end(&key, wait, by_value, retain)
        })? {
            Ok(v) => {
                let result = match v {
                    JsValue::Object(kind) => {
                        let handle = id.clone();
                        if let Some((key, _, name)) =
                            self.on(document, move |p| p.describe(&handle))?
                        {
                            self.nodes
                                .insert(frames::number(document, key), (document, key));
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
                    && let Some(group) = group
                {
                    self.groups
                        .entry(group)
                        .or_default()
                        .push(handle.to_owned());
                }
                Ok(json!({"result":result}))
            }
            Err(e) if e.describe().contains(DESTROYED) => Ok(Value::Null),
            Err(e) => Ok(exception(&e)),
        }
    }
}

const DESTROYED: &str = "Execution context was destroyed";

/// Answer who asked for a script with its result, or say that it has gone
/// with its document.
fn tell_end(s: &Socket, session: &Value, id: &Value, result: Value) -> Result<(), Error> {
    let answer = if result.is_null() {
        json!({"id":id,"error":{"code":-32000,"message":format!("{DESTROYED}.")}})
    } else {
        json!({"id":id,"result":result})
    };
    send_to(s, session, answer)
}

/// The picture or PDF a command asks for. As in Chrome, a PDF is on paper.
fn shot(method: &str, p: &Value, transparent: bool) -> crate::render::Shot {
    let number = |value: &Value, usual: f64| value.as_f64().unwrap_or(usual);
    if method == "Page.printToPDF" {
        let mut shot = crate::render::Shot::of("pdf");
        let inches = |key: &str, usual: f64| format!("{}in", number(&p[key], usual));
        let sides = ["marginTop", "marginRight", "marginBottom", "marginLeft"];
        shot.paper = crate::picture::Paper {
            paper: Some(format!(
                "{}x{}",
                inches("paperWidth", 8.5),
                inches("paperHeight", 11.0)
            )),
            landscape: p["landscape"] == true,
            margin: Some(sides.map(|side| inches(side, 0.4)).join(" ")),
            pages: p["pageRanges"]
                .as_str()
                .filter(|pages| !pages.trim().is_empty())
                .map(str::to_owned),
            no_background: p["printBackground"] != true,
            scale: p["scale"].as_f64(),
            ..Default::default()
        };
        return shot;
    }
    let mut shot = crate::render::Shot::of(p["format"].as_str().unwrap_or("png"));
    shot.picture.quality = p["quality"].as_u64().map(|n| n.clamp(1, 100) as u8);
    shot.picture.transparent = transparent && shot.format == "png";
    let clip = &p["clip"];
    if clip.is_object() {
        shot.picture.clip = Some(
            ["x", "y", "width", "height"]
                .map(|key| number(&clip[key], 0.0))
                .to_vec(),
        );
        shot.picture.scale = clip["scale"].as_f64().filter(|scale| *scale != 1.0);
    }
    shot.full = p["captureBeyondViewport"] == true && !clip.is_object();
    shot
}

/// Write a file where the client wants it, and tell it.
fn save(s: &Socket, frame: &str, file: &File, saving: &Saving) -> Result<(), Error> {
    let guid = crate::http::session_id();
    let tell = |method: &str, params: Value| match &saving.session {
        Some(session) => event(s, session, method, params),
        None => Ok(()),
    };
    tell(
        "Browser.downloadWillBegin",
        json!({"frameId":frame,"guid":guid,"url":file.url,"suggestedFilename":file.name}),
    )?;
    let written = saving.folder.as_ref().is_some_and(|folder| {
        let mut path = folder.join(if saving.numbered { &guid } else { &file.name });
        // Never over what is there.
        for n in 1..1000 {
            let made = std::fs::File::create_new(&path);
            match made.and_then(|mut to| to.write_all(&file.bytes)) {
                Ok(()) => return true,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    path = folder.join(format!("{n}-{}", file.name));
                }
                Err(_) => return false,
            }
        }
        false
    });
    let size = file.bytes.len();
    let state = if written { "completed" } else { "canceled" };
    tell(
        "Browser.downloadProgress",
        json!({"guid":guid,"totalBytes":size,"receivedBytes":size,"state":state}),
    )
}

fn exception(e: &stint_js::JsError) -> Value {
    let message = e.describe();
    if std::env::var_os("STINT_CDP_TRACE").is_some() {
        eprintln!("evaluation error {message} {:?}", e.stack)
    }
    json!({"result":{"type":"undefined"},"exceptionDetails":{"exceptionId":1,"text":message,"exception":{"type":"object","subtype":"error","description":message},"lineNumber":0,"columnNumber":0}})
}

fn send_to(socket: &Socket, session: &Value, mut data: Value) -> Result<(), Error> {
    if session.is_string() {
        data["sessionId"] = session.clone();
    }
    send(socket, data)
}
fn event(s: &Socket, session: &Value, method: &str, params: Value) -> Result<(), Error> {
    send_to(s, session, json!({"method":method,"params":params}))
}
fn close(s: &Socket, mut target: Target) -> Result<(), Error> {
    target.abandon(s)?;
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
/// The target a command is about. Beside its first session, which is called
/// as it is, a target may have others: `2~1`, `2~2` and so on.
fn target_of<'a>(p: &'a Value, session: &'a Value) -> &'a str {
    let session = session.as_str().filter(|session| *session != "browser");
    let named = p["targetId"].as_str().or(session).unwrap_or("1");
    named.split('~').next().unwrap_or(named)
}

/// Reads from a client, and leaves the writing to its [`Socket`].
struct Reading(TcpStream);
impl Read for Reading {
    fn read(&mut self, data: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(data)
    }
}
impl Write for Reading {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        Ok(data.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

type Contexts = Arc<Mutex<BTreeMap<String, Shared>>>;

/// Hand on what the client asks, in order, until it goes. What a page that
/// is loading may wait for is answered here and now: requests held for the
/// client, and the cookies that go with one it makes itself.
fn listen(
    socket: &Socket,
    stream: TcpStream,
    held: &Held,
    contexts: &Contexts,
    tx: &mpsc::Sender<Said>,
) -> Result<(), Error> {
    let mut reader = WebSocket::from_raw_socket(Reading(stream), Role::Server, None);
    loop {
        let text = match reader.read()? {
            Message::Text(text) => text,
            Message::Ping(data) => {
                socket.send(Message::Pong(data))?;
                continue;
            }
            Message::Close(_) => {
                let _ = socket.send(Message::Close(None));
                return Ok(());
            }
            _ => continue,
        };
        let msg: Value = serde_json::from_str(&text)?;
        let (method, p) = (msg["method"].as_str().unwrap_or(""), &msg["params"]);
        let session = &msg["sessionId"];
        let target = target_of(p, session);
        held.closing(method, target, &p["browserContextId"]);
        let answer = held.command(method, target, p).or_else(|| {
            let contexts = contexts.lock().unwrap_or_else(PoisonError::into_inner);
            network::storage(&contexts, method, p)
        });
        match answer {
            Some(answer) => {
                let mut data = match answer {
                    Ok(result) => json!({"id":msg["id"],"result":result}),
                    Err(message) => {
                        json!({"id":msg["id"],"error":{"code":-32602,"message":message}})
                    }
                };
                if session.is_string() {
                    data["sessionId"] = session.clone();
                }
                send(socket, data)?;
            }
            None => tx
                .send(Said::Command(msg))
                .map_err(|_| "The browser is closed")?,
        }
    }
}

fn commands(
    socket: WebSocket<TcpStream>,
    io: &tokio::runtime::Handle,
    door: &Door,
) -> Result<(), Error> {
    let stream = socket.get_ref().try_clone()?;
    let reading = stream.try_clone()?;
    let (s, held) = (Socket::new(socket), Held::default());
    let (tx, rx) = mpsc::channel();
    let session = Shared::default();
    let wire = Wire::new(&s, &held, &tx, "1", "default");
    let first = Target::new(
        io,
        session.new_tab(),
        "1".into(),
        "default".into(),
        "about:blank",
        wire,
    )?;
    let contexts = Contexts::default();
    contexts
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert("default".into(), session);
    let mut browser = Browser {
        io: io.clone(),
        held: held.clone(),
        tell: tx.clone(),
        targets: BTreeMap::from([("1".to_owned(), first)]),
        contexts: contexts.clone(),
        discover: false,
        auto: false,
        sequence: 1,
        windows: BTreeMap::new(),
        saving: BTreeMap::new(),
        remote: door.remote(),
        trace: std::env::var_os("STINT_CDP_TRACE").is_some(),
    };
    let (socket, holding) = (s.clone(), held.clone());
    let reader = std::thread::spawn(move || {
        let result = listen(&socket, reading, &holding, &contexts, &tx);
        // Nobody is left to say what becomes of these.
        holding.close();
        let _ = tx.send(Said::Gone);
        result.map_err(|e| e.to_string())
    });
    while let Ok(said) = rx.recv() {
        let msg = match said {
            Said::Command(msg) => msg,
            Said::Settled(target, key) => {
                browser.settled(&s, &target, &key)?;
                browser.attend(&s)?;
                continue;
            }
            Said::Leaving(target) => {
                if let Some(target) = browser.targets.get_mut(&target) {
                    target.wire.leaving.store(false, Ordering::SeqCst);
                    target.leave(&s)?;
                }
                browser.attend(&s)?;
                continue;
            }
            Said::Gone => break,
        };
        let answer = browser.command(&s, &msg);
        browser.attend(&s)?;
        let answer = match answer {
            Ok(Some(result)) => json!({"id":msg["id"],"result":result}),
            Ok(None) => continue,
            Err(e) if e.is::<tungstenite::Error>() => return Err(e),
            Err(e) => json!({"id":msg["id"],"error":{"code":-32000,"message":e.to_string()}}),
        };
        send_to(&s, &msg["sessionId"], answer)?;
        if msg["method"] == "Browser.close" {
            let _ = s.send(Message::Close(None));
            let _ = stream.shutdown(std::net::Shutdown::Both);
            return Ok(());
        }
    }
    match reader.join() {
        // As a client that just goes away leaves it.
        Ok(Err(e)) if !e.contains("Connection reset") => Err(e.into()),
        _ => Ok(()),
    }
}

struct Browser {
    io: tokio::runtime::Handle,
    held: Held,
    tell: mpsc::Sender<Said>,
    targets: BTreeMap<String, Target>,
    contexts: Contexts,
    discover: bool,
    auto: bool,
    sequence: u64,
    /// The targets that pages opened, by the page and its number for them.
    windows: BTreeMap<(String, u64), String>,
    /// Where files go, by the context whose pages give them. `None` for the
    /// contexts nothing was said of.
    saving: BTreeMap<Option<String>, Saving>,
    /// Whether clients come from other machines, which have no say in what
    /// is written on this one.
    remote: bool,
    trace: bool,
}

/// What a client wants done with the files pages give.
#[derive(Clone)]
struct Saving {
    folder: Option<std::path::PathBuf>,
    /// Name each by its number rather than by its own name.
    numbered: bool,
    /// Whether, and in which session, the client is told of them.
    session: Option<Value>,
}

impl Browser {
    /// See to what pages gave to save, and what they opened beside
    /// themselves.
    fn attend(&mut self, s: &Socket) -> Result<(), Error> {
        let mut opened = Vec::new();
        for target in self.targets.values_mut() {
            for file in target.tab.files.drain(..) {
                let own = Some(target.context.clone());
                let saving = self.saving.get(&own).or_else(|| self.saving.get(&None));
                if let Some(saving) = saving {
                    save(s, &target.id, &file, saving)?;
                }
            }
            for (window, url) in target.tab.opened.drain(..) {
                opened.push(((target.id.clone(), window), target.context.clone(), url));
            }
        }
        for (window, context, url) in opened {
            let known = self.windows.get(&window);
            if let Some(target) = known.and_then(|key| self.targets.get_mut(key)) {
                let session = match target.attached {
                    true => json!(target.id),
                    false => Value::Null,
                };
                target.navigate(s, &session, &url)?;
            } else if known.is_none() && self.targets.len() < 32 {
                let opener = Some(window.0.clone());
                let key = self.open(s, &Value::Null, &context, &url, opener)?;
                self.windows.insert(window, key);
            }
        }
        Ok(())
    }

    /// Open a page in a target of its own.
    fn open(
        &mut self,
        s: &Socket,
        session: &Value,
        context: &str,
        url: &str,
        opener: Option<String>,
    ) -> Result<String, Error> {
        self.sequence += 1;
        let key = self.sequence.to_string();
        let shared = {
            let contexts = self.contexts.lock().unwrap_or_else(PoisonError::into_inner);
            contexts.get(context).ok_or("No such context")?.new_tab()
        };
        let make = |url: &str| {
            let wire = Wire::new(s, &self.held, &self.tell, &key, context);
            let shared = shared.clone();
            Target::new(&self.io, shared, key.clone(), context.into(), url, wire)
        };
        let mut target = match make(url) {
            // Whoever opened it hears of it in any case.
            Err(_) if opener.is_some() => make("about:blank")?,
            made => made?,
        };
        target.opener = opener;
        if self.discover {
            let info = json!({"targetInfo":target.info()});
            event(s, session, "Target.targetCreated", info)?;
        }
        if self.auto {
            target.attach(s)?;
        }
        self.targets.insert(key.clone(), target);
        Ok(key)
    }

    /// Answer the command that waits for this script.
    fn settled(&mut self, s: &Socket, target: &str, key: &str) -> Result<(), Error> {
        let Some(target) = self.targets.get_mut(target) else {
            return Ok(());
        };
        let Some(at) = target.waits.iter().position(|wait| wait.key == key) else {
            return Ok(());
        };
        let begun = target.waits.remove(at);
        let (id, session) = (begun.id.clone(), begun.session.clone());
        match target.answer(s, &id, &session, Ok(begun)) {
            Err(e) if !e.is::<tungstenite::Error>() => {
                let error = json!({"code":-32000,"message":e.to_string()});
                send_to(s, &session, json!({"id":id,"error":error}))
            }
            other => other,
        }
    }

    /// Carry out a command and answer its result, or nothing when that was
    /// sent already.
    fn command(&mut self, s: &Socket, msg: &Value) -> Result<Option<Value>, Error> {
        let Self {
            targets,
            contexts,
            discover,
            auto,
            sequence,
            saving,
            remote,
            trace,
            ..
        } = self;
        // Never kept while a command runs: the reader asks it for cookies.
        let contexts = || contexts.lock().unwrap_or_else(PoisonError::into_inner);
        let id = &msg["id"];
        let session = &msg["sessionId"];
        let p = &msg["params"];
        let method = msg["method"].as_str().unwrap_or("");
        let key = target_of(p, session);
        // One that asks about the browser rather than a page.
        let root = session.is_null() || session == "browser";
        let context = p["browserContextId"].as_str().unwrap_or("default");
        if *trace {
            eprintln!("{session} {id} {method}")
        }
        let result = match method {
            "Browser.getVersion" => {
                json!({"protocolVersion":"1.3","product":concat!("Stint/", env!("CARGO_PKG_VERSION")),"revision":"","userAgent":"Stint Headless","jsVersion":stint_js::Engine::v8_version()})
            }
            "Target.getBrowserContexts" => {
                json!({"browserContextIds":contexts().keys().filter(|k|*k!="default").collect::<Vec<_>>()})
            }
            "Target.createBrowserContext" => {
                *sequence += 1;
                let context = format!("context-{sequence}");
                contexts().insert(context.clone(), Shared::default());
                json!({"browserContextId":context})
            }
            "Target.disposeBrowserContext" if context != "default" => {
                contexts().remove(context);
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
            "Target.getTargetInfo" if root && p["targetId"].is_null() => {
                json!({"targetInfo":{"type":"browser","targetId":"browser","title":"Stint","url":"","attached":true}})
            }
            "Target.setDiscoverTargets" => {
                *discover = p["discover"] == true;
                if *discover {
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
                if root {
                    *auto = p["autoAttach"] == true;
                    if *auto {
                        for t in targets.values_mut().filter(|t| !t.attached) {
                            t.attach(s)?;
                        }
                    }
                }
                json!({})
            }
            "Target.createTarget" if contexts().contains_key(context) && targets.len() < 32 => {
                let url = p["url"].as_str().filter(|url| !url.is_empty());
                let url = url.unwrap_or("about:blank");
                let key = self.open(s, session, context, url, None)?;
                return Ok(Some(json!({"targetId":key})));
            }
            "Target.closeTarget" | "Page.close" => {
                let closed = targets.remove(key);
                let success = closed.is_some();
                if let Some(t) = closed {
                    close(s, t)?;
                }
                json!({"success":success})
            }
            "Browser.close" => json!({}),
            "Target.attachToBrowserTarget" => json!({"sessionId":"browser"}),
            "Target.detachFromTarget" => {
                let session = p.get("sessionId").unwrap_or(session);
                if let Some(t) = targets.get(target_of(&json!({}), session)) {
                    t.wire.detach(session);
                }
                json!({})
            }
            "Browser.setWindowBounds" => json!({}),
            "Browser.setDownloadBehavior" | "Page.setDownloadBehavior" => {
                let behavior = p["behavior"].as_str().unwrap_or("default");
                let folder = p["downloadPath"].as_str().map(std::path::PathBuf::from);
                let allowed = behavior.starts_with("allow") && !*remote;
                let rule = Saving {
                    folder: folder.filter(|folder| allowed && folder.is_absolute()),
                    numbered: behavior == "allowAndName",
                    session: (p["eventsEnabled"] == true).then(|| session.clone()),
                };
                saving.insert(p["browserContextId"].as_str().map(str::to_owned), rule);
                json!({})
            }
            "Browser.getWindowForTarget" => {
                json!({"windowId":1,"bounds":{"windowState":"normal","width":1280,"height":720,"left":0,"top":0}})
            }
            _ => {
                let Some(t) = targets.get_mut(key) else {
                    return Err("No such target".into());
                };
                if let Some(done) = t.network(method, p) {
                    return Ok(Some(done?));
                }
                match method {
                    "Target.getTargetInfo" => json!({"targetInfo":t.info()}),
                    "Target.attachToTarget" if !t.attached => {
                        t.attach(s)?;
                        json!({"sessionId":key})
                    }
                    // Another beside the first.
                    "Target.attachToTarget" => {
                        t.serial += 1;
                        let another = format!("{key}~{}", t.serial);
                        t.wire.attach(json!(another));
                        event(
                            s,
                            session,
                            "Target.attachedToTarget",
                            json!({"sessionId":another,"targetInfo":t.info(),"waitingForDebugger":false}),
                        )?;
                        json!({"sessionId":another})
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
                    "Page.getFrameTree" => {
                        json!({"frameTree":{"frame":t.frame(),"childFrames":t.wire.tree(0)}})
                    }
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
                            return Err("Unknown history entry".into());
                        };
                        let url=t.history[index]["url"].as_str().unwrap_or_default().to_owned();
                        let result=t.navigate(s,session,&url)?;
                        if let Some(message)=result["errorText"].as_str(){
                            return Err(message.into());
                        }
                        t.current=index;
                        json!({})
                    }
                    "Page.navigate" | "Page.reload" => {
                        let url = p["url"].as_str().unwrap_or(&t.tab.url).to_string();
                        if let Some(id) = p["frameId"].as_str().filter(|id| *id != t.id) {
                            let info = t.wire.frame_of(id).ok_or("No frame with given id found")?;
                            return Ok(Some(t.navigate_frame(&info, &url)?));
                        }
                        let result=t.navigate(s, session, &url)?;
                        if method=="Page.navigate" && result.get("errorText").is_none(){
                            t.visited(&url, "typed");
                        }
                        result
                    }
                    "DOMStorage.getDOMStorageItems"|"DOMStorage.setDOMStorageItem"|"DOMStorage.removeDOMStorageItem"|"DOMStorage.clear"=>{
                        match t.storage(method,p) {
                            Ok(value)=>value,
                            Err(message)=>{return Err(message.into());}
                        }
                    }
                    "Storage.getStorageKeyForFrame" if p["frameId"]==t.id=> json!({"storageKey":format!("{}/",t.origin())}),
                    "Page.setLifecycleEventsEnabled" => {
                        // As in Chrome, with what the page there has been through.
                        if p["enabled"] == true {
                            for name in ["init", "DOMContentLoaded", "load"] {
                                let about = json!({"frameId":t.id,"loaderId":t.loader_id(),"name":name,"timestamp":start_time()});
                                event(s, session, "Page.lifecycleEvent", about)?;
                            }
                        }
                        json!({})
                    }
                    "Runtime.enable" => {
                        t.world(s, session, 0)?;
                        t.wire.tell_contexts(session);
                        json!({})
                    }
                    "Page.createIsolatedWorld" | "Page.addScriptToEvaluateOnNewDocument" => {
                        let name = p["worldName"].as_str().unwrap_or("");
                        let mut worlds = wire::lock(&t.wire.worlds);
                        let index = worlds.iter().position(|w| w == name).unwrap_or_else(|| {
                            worlds.push(name.to_owned());
                            worlds.len() - 1
                        });
                        drop(worlds);
                        let frame = p["frameId"].as_str().filter(|id| *id != t.id);
                        if let Some(id) = frame.filter(|_| method == "Page.createIsolatedWorld") {
                            let info = t.wire.frame_of(id).ok_or("No frame for given id found")?;
                            let about = t.wire.context(&info, index);
                            let id = about["context"]["id"].clone();
                            event(s, session, "Runtime.executionContextCreated", about)?;
                            json!({"executionContextId":id})
                        } else if method == "Page.createIsolatedWorld" {
                            t.world(s, session, index)?;
                            json!({"executionContextId":frames::context(t.loader, 0, index)})
                        } else {
                            t.serial += 1;
                            if let Some(source) = p["source"].as_str().filter(|s| !s.is_empty()) {
                                t.tab.scripts.insert(t.serial, source.to_owned());
                            }
                            json!({"identifier":t.serial.to_string()})
                        }
                    }
                    "Runtime.evaluate" | "Runtime.callFunctionOn" => {
                        match t.begin(p, id, session)? {
                            // Later commands may be what it waits for.
                            Ok(begun) if begun.wait => {
                                t.wire.await_end(&begun.key);
                                t.waits.push(begun);
                                t.tab.run(|_| ())?;
                            }
                            begun => t.answer(s, id, session, begun)?,
                        }
                        return Ok(None);
                    }
                    "Page.removeScriptToEvaluateOnNewDocument" => {
                        if let Some(n) = p["identifier"].as_str().and_then(|id| id.parse().ok()).filter(|n|*n!=0) {
                            t.tab.scripts.remove(&n);
                        }
                        json!({})
                    }
                    "Emulation.setTimezoneOverride" => {
                        let zone = p["timezoneId"].as_str().filter(|zone| !zone.is_empty());
                        t.tab.options.timezone = zone.map(str::to_owned);
                        let wanted = t.tab.options.timezone.clone();
                        if !t.tab.run(move |page| page.set_timezone(wanted.as_deref()))? {
                            t.tab.options.timezone = None;
                            return Err("Invalid timezone ID".into());
                        }
                        json!({})
                    }
                    "Emulation.setEmulatedMedia" => {
                        t.tab.media.clear();
                        if let Some(kind) = p["media"].as_str().filter(|kind| !kind.is_empty()) {
                            t.tab.media.insert("media".into(), kind.into());
                        }
                        for feature in p["features"].as_array().into_iter().flatten() {
                            if let (Some(name), Some(value)) = (feature["name"].as_str(), feature["value"].as_str())
                                && !value.is_empty()
                            {
                                t.tab.media.insert(name.into(), value.into());
                            }
                        }
                        t.tab.tell_media()?;
                        json!({})
                    }
                    "Emulation.setDefaultBackgroundColorOverride" => {
                        t.transparent = p["color"]["a"] == 0;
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
                        if let Err(message) = t.input(p) {
                            return Err(message.into());
                        }
                        t.follow(s, session, true)?;
                        json!({})
                    }
                    "Page.getLayoutMetrics" => {
                        let (w, h) = t.tab.size;
                        let whole = "[document.documentElement.scrollWidth,document.documentElement.scrollHeight,scrollX,scrollY]";
                        let whole = crate::query::evaluate(&t.tab, whole.into()).unwrap_or_default();
                        let side = |at: usize, least: u32| whole[at].as_f64().unwrap_or(0.0).max(f64::from(least));
                        let viewport = json!({"pageX":side(2, 0),"pageY":side(3, 0),"offsetX":0,"offsetY":0,"scale":1,"clientWidth":w,"clientHeight":h});
                        let content = json!({"x":0,"y":0,"width":side(0, w),"height":side(1, h)});
                        json!({"layoutViewport":viewport,"visualViewport":viewport,"cssLayoutViewport":viewport,"cssVisualViewport":viewport,"contentSize":content,"cssContentSize":content})
                    }
                    "DOM.getContentQuads" | "DOM.getBoxModel" => {
                        let node = t.node_key(p).ok();
                        let q = t.tab.run(move |page| {
                            let (document, key) = node?;
                            frames::corners(page, document, key)
                        })?;
                        let q = q.ok_or("Unknown element")?;
                        if q.len() != 8 {
                            return Err("Invalid geometry".into());
                        }
                        if method == "DOM.getContentQuads" {
                            json!({"quads":[q]})
                        } else {
                            json!({"model":{"content":q,"border":q,"padding":q,"margin":q,"width":q[2]-q[0],"height":q[5]-q[1]}})
                        }
                    }
                    "DOM.scrollIntoViewIfNeeded" => {
                        if let Ok((document, key)) = t.node_key(p) {
                            t.tab
                                .run(move |page| frames::scroll_to(page, document, key))?;
                        }
                        json!({})
                    }
                    "Page.captureScreenshot" | "Page.printToPDF" => {
                        let shot = shot(method, p, t.transparent);
                        let data = crate::render::encoded(&t.tab, &shot)?;
                        if p["transferMode"] == "ReturnAsStream" {
                            use base64::Engine;
                            let data = base64::engine::general_purpose::STANDARD.decode(data)?;
                            t.serial += 1;
                            let handle = t.serial.to_string();
                            t.streams.insert(handle.clone(), (data, 0));
                            json!({"data":"","stream":handle})
                        } else {
                            json!({"data":data})
                        }
                    }
                    "IO.read" => {
                        use base64::Engine;
                        let handle = p["handle"].as_str().unwrap_or("");
                        let (data, at) = t.streams.get_mut(handle).ok_or("Invalid stream handle")?;
                        let from = p["offset"].as_u64().map_or(*at, |from| from as usize);
                        let from = from.min(data.len());
                        let size = p["size"].as_u64().map_or(1 << 20, |size| size as usize);
                        *at = from.saturating_add(size.clamp(1, 8 << 20)).min(data.len());
                        let part = base64::engine::general_purpose::STANDARD.encode(&data[from..*at]);
                        json!({"base64Encoded":true,"data":part,"eof":*at == data.len()})
                    }
                    "IO.close" => {
                        t.streams.remove(p["handle"].as_str().unwrap_or(""));
                        json!({})
                    }
                    "Runtime.addBinding"|"Runtime.removeBinding"=>match t.binding(p,method=="Runtime.addBinding"){
                        Ok(data)=>data,
                        Err(message)=>{return Err(message.into());}
                    },
                    "Runtime.getProperties"=>t.properties(p)?,
                    "Runtime.awaitPromise"=>t.evaluate(&json!({"objectId":p["promiseObjectId"],"functionDeclaration":"function(){return this}","awaitPromise":true,"returnByValue":p["returnByValue"]}))?,
                    "Runtime.releaseObjectGroup"=>{
                        if let Some(ids)=p["objectGroup"].as_str().and_then(|group|t.groups.remove(group)){
                            t.tab.run(move |page| {
                                for id in ids {
                                    page.within(frames::of_handle(&id), |page| page.release(&id));
                                }
                            })?;
                        }
                        json!({})
                    }
                    "Runtime.releaseObject" => {
                        let id = p["objectId"].as_str().unwrap_or("").to_owned();
                        t.tab.run(move |page| {
                            page.within(frames::of_handle(&id), |page| page.release(&id));
                        })?;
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
                            Err(message)=>{return Err(message.into());}
                        }
                    }
                    "DOM.getFrameOwner" => {
                        let id = p["frameId"].as_str().unwrap_or("");
                        let info = t.wire.frame_of(id).ok_or("Frame with the given id was not found.")?;
                        let over = t.wire.frame_of(&t.wire.frame_id(info.over));
                        let document = over.map_or(0, |info| info.document);
                        let number = frames::number(document, info.element);
                        t.nodes.insert(number, (document, info.element));
                        json!({"backendNodeId":number,"nodeId":number})
                    }
                    "DOM.resolveNode" => {
                        let n = p["backendNodeId"]
                            .as_u64()
                            .or_else(|| p["nodeId"].as_u64())
                            .unwrap_or(0);
                        t.serial += 1;
                        let node = t.node_key(&json!({"nodeId":n})).ok();
                        let document = node.map_or(0, |(document, _)| document);
                        let handle = frames::handle(&t.loader_id(), t.serial, document);
                        let new_id = handle.clone();
                        if let Some((_, key)) = node
                            && t.on(document, move |page| page.resolve(key, &new_id))?.is_some()
                        {
                            json!({"object":{"type":"object","subtype":"node","objectId":handle}})
                        } else {
                            return Err("Unknown node".into());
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
                    | "Log.enable"
                    | "Runtime.runIfWaitingForDebugger"
                    | "Page.bringToFront"
                    | "Target.activateTarget"
                    | "Emulation.setFocusEmulationEnabled"
                    | "Emulation.setTouchEmulationEnabled"
                    | "Runtime.disable" => json!({}),
                    _ => {
                        if *trace {
                            eprintln!("unsupported {method}")
                        }
                        send_to(
                            s,
                            session,
                            json!({"id":id,"error":{"code":-32601,"message":format!("Unsupported command {method}")}}),
                        )?;
                        return Ok(None);
                    }
                }
            }
        };
        Ok(Some(result))
    }
}
