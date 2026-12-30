//! What a target tells its client without being asked: its requests, what
//! its page says, and calls of its bindings. And the requests it holds until
//! the client says what is to become of them.
use super::{Error, Value, frames::Known, frames::context, json, start_time};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    collections::{BTreeSet, HashMap, VecDeque},
    future::Future,
    net::TcpStream,
    pin::Pin,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::Sender,
    },
    time::{Duration, Instant},
};
use stint_core::loader::LivePage;
use stint_js::JsValue;
use stint_net::{Bytes, Changes, Destination, Ending, Request, Verdict, Watch};
use tokio::sync::oneshot;
use tungstenite::{Message, WebSocket};

/// Bodies kept for `Network.getResponseBody`; past it the oldest go.
const MAX_BODIES: usize = 64 << 20;
/// How long a page asks for nothing before its network counts as idle.
const QUIET: Duration = Duration::from_millis(500);

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the thread that carries out commands is told.
pub enum Said {
    Command(Value),
    /// A script of this target has the result its caller waits for.
    Settled(String, String),
    /// The page of this target is to be left for another.
    Leaving(String),
    /// The client has gone.
    Gone,
}

/// The writing half of a client's socket, for every thread with something to
/// say. Another thread reads.
#[derive(Clone)]
pub struct Socket(Arc<Mutex<WebSocket<TcpStream>>>);

impl Socket {
    pub fn new(socket: WebSocket<TcpStream>) -> Self {
        Self(Arc::new(Mutex::new(socket)))
    }
    pub fn send(&self, message: Message) -> Result<(), Error> {
        Ok(lock(&self.0).send(message)?)
    }
    pub fn event(&self, session: &Value, method: &str, params: Value) {
        let mut data = json!({"method":method,"params":params});
        if session.is_string() {
            data["sessionId"] = session.clone();
        }
        // A client that is gone is noticed by who reads from it.
        let _ = self.send(Message::Text(data.to_string().into()));
    }
}

/// A request held for the client.
struct Waiting {
    target: String,
    context: String,
    answer: oneshot::Sender<Verdict>,
}

#[derive(Default)]
struct Holding {
    closed: bool,
    waiting: HashMap<String, Waiting>,
    /// Which requests of each target the client wants to be asked about, by
    /// address and kind.
    patterns: HashMap<String, Vec<(String, Option<String>)>>,
}

/// The requests held for the client, by the number it knows them by. It is
/// the thread that reads from the client who settles them: the one that
/// carries out commands may be waiting for the very load they belong to.
#[derive(Clone, Default)]
pub struct Held(Arc<Mutex<Holding>>);

impl Held {
    /// Hold a request, if the client wants to be asked about it.
    fn hold(&self, wire: &Wire, id: &str, url: &str, kind: &str) -> Option<Answer> {
        let mut held = lock(&self.0);
        let mut patterns = held.patterns.get(&wire.target)?.iter();
        let wanted = patterns.any(|(pattern, only)| {
            stint_net::like(pattern, url) && only.as_deref().is_none_or(|only| only == kind)
        });
        if !wanted || held.closed {
            return None;
        }
        let (answer, receiver) = oneshot::channel();
        let waiting = Waiting {
            target: wire.target.clone(),
            context: wire.context.clone(),
            answer,
        };
        held.waiting.insert(id.to_owned(), waiting);
        Some(receiver)
    }
    fn settle(&self, which: impl Fn(&Waiting) -> bool, verdict: &Verdict) {
        for (_, held) in lock(&self.0).waiting.extract_if(|_, held| which(held)) {
            let _ = held.answer.send(verdict.clone());
        }
    }
    /// Fail all there are, and hold no more.
    pub fn close(&self) {
        lock(&self.0).closed = true;
        self.settle(|_| true, &Verdict::Fail("net::ERR_ABORTED".into()));
    }
    /// Fail those of a page that is to be closed, which a load may wait for.
    pub fn closing(&self, method: &str, target: &str, context: &Value) {
        let gone = Verdict::Fail("net::ERR_ABORTED".into());
        match method {
            "Target.closeTarget" | "Page.close" => self.settle(|held| held.target == target, &gone),
            "Target.disposeBrowserContext" => self.settle(|held| *context == *held.context, &gone),
            "Browser.close" => self.close(),
            _ => {}
        }
    }
    /// Carry out a command of the `Fetch` domain, or say what is wrong with
    /// it. [`None`] for any other command.
    pub fn command(&self, method: &str, target: &str, p: &Value) -> Option<Result<Value, String>> {
        let verdict = match method {
            "Fetch.enable" => {
                let list = p["patterns"].as_array().cloned();
                let patterns = list.unwrap_or_else(|| vec![json!({})]);
                // Answers are not held, only requests.
                let patterns = patterns.iter().filter(|p| p["requestStage"] != "Response");
                let read = |p: &Value| {
                    let url = p["urlPattern"].as_str().unwrap_or("*");
                    (url.into(), p["resourceType"].as_str().map(str::to_owned))
                };
                let patterns = patterns.map(read).collect();
                lock(&self.0).patterns.insert(target.into(), patterns);
                return Some(Ok(json!({})));
            }
            "Fetch.disable" => {
                lock(&self.0).patterns.remove(target);
                let go = Verdict::Continue(Changes::default());
                self.settle(|held| held.target == target, &go);
                return Some(Ok(json!({})));
            }
            "Fetch.continueRequest" => changes(p).map(Verdict::Continue),
            "Fetch.fulfillRequest" => decode(&p["body"]).map(|body| Verdict::Fulfil {
                status: p["responseCode"].as_u64().unwrap_or(200) as u16,
                headers: headers(&p["responseHeaders"]),
                body,
            }),
            "Fetch.failRequest" => Ok(Verdict::Fail(format!(
                "net::ERR_{}",
                match p["errorReason"].as_str().unwrap_or("Failed") {
                    "Aborted" => "ABORTED",
                    "AccessDenied" => "ACCESS_DENIED",
                    "AddressUnreachable" => "ADDRESS_UNREACHABLE",
                    "BlockedByClient" => "BLOCKED_BY_CLIENT",
                    "BlockedByResponse" => "BLOCKED_BY_RESPONSE",
                    "ConnectionAborted" => "CONNECTION_ABORTED",
                    "ConnectionClosed" => "CONNECTION_CLOSED",
                    "ConnectionFailed" => "CONNECTION_FAILED",
                    "ConnectionRefused" => "CONNECTION_REFUSED",
                    "ConnectionReset" => "CONNECTION_RESET",
                    "InternetDisconnected" => "INTERNET_DISCONNECTED",
                    "NameNotResolved" => "NAME_NOT_RESOLVED",
                    "TimedOut" => "TIMED_OUT",
                    _ => "FAILED",
                }
            ))),
            _ => return None,
        };
        Some(verdict.and_then(|verdict| {
            let id = p["requestId"].as_str().unwrap_or("");
            let held = lock(&self.0).waiting.remove(id);
            // One the page no longer waits for is settled as well.
            let _ = held.ok_or("Invalid InterceptionId.")?.answer.send(verdict);
            Ok(json!({}))
        }))
    }
}

type Answer = oneshot::Receiver<Verdict>;

fn decode(text: &Value) -> Result<Bytes, String> {
    let data = STANDARD.decode(text.as_str().unwrap_or(""));
    data.map(Bytes::from).map_err(|e| e.to_string())
}

fn headers(list: &Value) -> Vec<(String, String)> {
    let pair = |h: &Value| {
        let name = h["name"].as_str()?.to_ascii_lowercase();
        Some((name, h["value"].as_str()?.to_owned()))
    };
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(pair)
        .collect()
}

fn changes(p: &Value) -> Result<Changes, String> {
    let text = |key: &str| p[key].as_str().map(str::to_owned);
    let mut headers = headers(&p["headers"]);
    // What follows from the rest of the request is not the client's to say.
    headers.retain(|(name, _)| !matches!(name.as_str(), "host" | "content-length" | "cookie"));
    Ok(Changes {
        url: text("url"),
        method: text("method"),
        headers,
        body: match &p["postData"] {
            Value::Null => None,
            data => Some(decode(data)?),
        },
    })
}

/// Header lists as CDP has them: one value a name, lines apart.
pub fn header_map(list: &[(String, String)]) -> Value {
    let mut map = serde_json::Map::new();
    for (name, value) in list {
        match map.get_mut(name) {
            Some(Value::String(kept)) => {
                kept.push('\n');
                kept.push_str(value);
            }
            _ => {
                map.insert(name.clone(), json!(value));
            }
        }
    }
    Value::Object(map)
}

fn kind(destination: Destination) -> &'static str {
    match destination {
        Destination::Document | Destination::Iframe => "Document",
        Destination::Script => "Script",
        Destination::Style => "Stylesheet",
        Destination::Image => "Image",
        Destination::Font => "Font",
        Destination::Xhr => "XHR",
        Destination::Fetch => "Fetch",
        Destination::Other => "Other",
    }
}

/// Whether two addresses are of one resource.
fn same(a: &str, b: &str) -> bool {
    let parse = |text: &str| {
        let mut url = url::Url::parse(text).ok()?;
        url.set_fragment(None);
        Some(url)
    };
    a == b || parse(a).is_some_and(|a| Some(a) == parse(b))
}

#[derive(Default)]
struct Bodies {
    kept: VecDeque<(String, Bytes)>,
    bytes: usize,
}

/// A request on its way: what the client knows it by, and the number of the
/// load it is part of.
struct Going {
    id: String,
    loader: String,
    load: u64,
    frame: String,
}

/// How the requests are going, those of the document shown and any left of
/// the one before it.
#[derive(Default)]
struct Traffic {
    going: HashMap<u64, Going>,
    /// When the last of the document's ended.
    quiet: Option<Instant>,
    /// Whether the client was told that they are over.
    told: bool,
}

/// What the client wants done to every request.
#[derive(Default)]
struct Rules {
    headers: Vec<(String, String)>,
    blocked: Vec<String>,
}

/// One target's line to its client.
pub struct Wire {
    pub socket: Socket,
    held: Held,
    pub target: String,
    context: String,
    /// The sessions events go to: none in particular, until a client has
    /// attached to the target.
    sessions: Mutex<Vec<Value>>,
    /// Scripts whose callers wait for what comes of them.
    awaited: Mutex<Vec<String>>,
    tell: Sender<Said>,
    /// The number of the document asked for last, and of the one shown.
    loading: AtomicU64,
    /// The highest number so far.
    latest: AtomicU64,
    pub shown: AtomicU64,
    /// The frames the client was told of.
    pub known: Mutex<Vec<Known>>,
    /// The names of the worlds every document has, the page's own first.
    pub worlds: Mutex<Vec<String>>,
    /// Whether the client knows of the document that scripts run in.
    told: AtomicBool,
    /// Whether it was said that the page is to be left for another.
    pub leaving: AtomicBool,
    /// Whether the load under way asked the network for its document.
    asked: AtomicBool,
    /// Whether what it asks for is a file, and not a page to show.
    saving: AtomicBool,
    next: AtomicU64,
    pub bindings: Mutex<BTreeSet<String>>,
    traffic: Mutex<Traffic>,
    rules: Mutex<Rules>,
    bodies: Mutex<Bodies>,
}

impl Wire {
    pub fn new(
        socket: &Socket,
        held: &Held,
        tell: &Sender<Said>,
        target: &str,
        context: &str,
    ) -> Arc<Self> {
        Arc::new(Self {
            socket: socket.clone(),
            held: held.clone(),
            target: target.to_owned(),
            context: context.to_owned(),
            sessions: Mutex::new(vec![Value::Null]),
            awaited: Mutex::default(),
            tell: tell.clone(),
            loading: AtomicU64::new(0),
            latest: AtomicU64::new(0),
            shown: AtomicU64::new(0),
            known: Mutex::default(),
            worlds: Mutex::new(vec![String::new()]),
            told: AtomicBool::new(true),
            leaving: AtomicBool::new(false),
            asked: AtomicBool::new(false),
            saving: AtomicBool::new(false),
            next: AtomicU64::new(0),
            bindings: Mutex::default(),
            traffic: Mutex::default(),
            rules: Mutex::default(),
            bodies: Mutex::default(),
        })
    }
    /// Send events to this session, too.
    pub fn attach(&self, session: Value) {
        let mut sessions = lock(&self.sessions);
        sessions.retain(|kept| kept.is_string() && *kept != session);
        sessions.push(session);
    }
    pub fn detach(&self, session: &Value) {
        lock(&self.sessions).retain(|kept| kept != session);
    }
    pub fn event(&self, method: &str, params: Value) {
        for session in lock(&self.sessions).clone() {
            self.socket.event(&session, method, params.clone());
        }
    }
    /// Say when the script begun as `key` is done.
    pub fn await_end(&self, key: &str) {
        lock(&self.awaited).push(key.to_owned());
    }
    /// The document asked for was a file: this one goes on.
    pub fn stay(&self, loader: u64) {
        self.loading.store(loader, Ordering::SeqCst);
        self.show(loader);
    }
    /// Another document is about to load. Answers its number.
    pub fn load(&self, saving: bool) -> u64 {
        self.saving.store(saving, Ordering::SeqCst);
        self.told.store(false, Ordering::SeqCst);
        self.asked.store(false, Ordering::SeqCst);
        let mut traffic = lock(&self.traffic);
        (traffic.quiet, traffic.told) = (None, false);
        let number = self.latest.fetch_add(1, Ordering::SeqCst) + 1;
        self.loading.store(number, Ordering::SeqCst);
        number
    }
    /// Whether the load asked the network for its document, and so told the
    /// client of it.
    pub fn asked(&self) -> bool {
        self.asked.load(Ordering::SeqCst)
    }
    /// The client knows this document and its contexts, and may hear from
    /// them.
    pub fn show(&self, loader: u64) {
        self.shown.store(loader, Ordering::SeqCst);
        self.told.store(true, Ordering::SeqCst);
    }
    fn loader_id(&self) -> String {
        format!("{}-{}", self.target, self.loading.load(Ordering::SeqCst))
    }
    /// Send these with every request from now on.
    pub fn set_headers(&self, headers: Vec<(String, String)>) {
        lock(&self.rules).headers = headers;
    }
    /// Refuse requests to these addresses from now on.
    pub fn block(&self, patterns: Vec<String>) {
        lock(&self.rules).blocked = patterns;
    }
    pub fn body(&self, id: &Value) -> Option<Bytes> {
        let bodies = lock(&self.bodies);
        let found = bodies.kept.iter().rev().find(|(kept, _)| *id == **kept);
        found.map(|(_, body)| body.clone())
    }
    /// Say once a document that its requests are over, when the page is
    /// done or has asked for nothing in a while.
    fn say_idle(&self, done: bool) {
        let mut traffic = lock(&self.traffic);
        let quiet = traffic.quiet.is_none_or(|at| at.elapsed() >= QUIET);
        let shown = self.shown.load(Ordering::SeqCst);
        let busy = traffic.going.values().any(|request| request.load == shown);
        if traffic.told || busy || !(done || quiet) {
            return;
        }
        traffic.told = true;
        drop(traffic);
        for name in ["networkAlmostIdle", "networkIdle"] {
            self.event("Page.lifecycleEvent", json!({"frameId":self.target,
                "loaderId":format!("{}-{shown}", self.target),"name":name,"timestamp":start_time()}));
        }
    }
    /// Keep a body for when it is asked for.
    fn keep(&self, id: &str, body: &Bytes) {
        let mut bodies = lock(&self.bodies);
        bodies.bytes += body.len();
        bodies.kept.push_back((id.to_owned(), body.clone()));
        while bodies.bytes > MAX_BODIES
            && let Some((_, gone)) = bodies.kept.pop_front()
        {
            bodies.bytes -= gone.len();
        }
    }
    /// Pass on what the page said and which bindings it called.
    pub fn after(&self, page: &mut LivePage<'_>, done: bool) {
        if !self.told.load(Ordering::SeqCst) {
            return;
        }
        lock(&self.awaited).retain(|key| {
            let settled = page.settled(key);
            if settled {
                let said = Said::Settled(self.target.clone(), key.clone());
                let _ = self.tell.send(said);
            }
            !settled
        });
        // The page goes on in the course of this, and its frames with it.
        let own = page.evaluate("__stintDrain()", false, true).ok();
        self.tell_frames(page);
        let shown = self.shown.load(Ordering::SeqCst);
        let names = lock(&self.bindings).clone();
        let mut beside = false;
        let frames = lock(&self.known).clone();
        let frames = frames.iter().filter_map(|(_, info)| info.as_ref());
        for document in std::iter::once(0).chain(frames.map(|info| info.document)) {
            let context = context(shown, document, 0);
            let calls = match document {
                0 => own.clone(),
                _ => page
                    .within(document, |page| page.peek("JSON.stringify(__stintDrain())"))
                    .flatten(),
            };
            let Some(JsValue::String(calls)) = calls else {
                continue;
            };
            let calls: Vec<Value> = serde_json::from_str(&calls).unwrap_or_default();
            for call in calls {
                beside |= call.get(0).is_none();
                if let (Some(name), Some(payload)) = (call[0].as_str(), call[1].as_str())
                    && names.contains(name)
                {
                    let said = json!({"name":name,"payload":payload,"executionContextId":context});
                    self.event("Runtime.bindingCalled", said);
                }
            }
        }
        for (document, entry) in page.console_by_document() {
            use stint_webapi::Level;
            let context = context(shown, document, 0);
            let at = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0.0, |t| t.as_secs_f64() * 1000.0);
            let text = entry.text;
            if entry.level == Level::Uncaught {
                self.event("Runtime.exceptionThrown", json!({"timestamp":at,"exceptionDetails":{
                    "exceptionId":1,"text":"Uncaught","lineNumber":0,"columnNumber":0,"executionContextId":context,
                    "exception":{"type":"object","subtype":"error","className":"Error","description":text}}}));
                continue;
            }
            let kind = match entry.level {
                Level::Warn => "warning",
                level => level.as_str(),
            };
            self.event(
                "Runtime.consoleAPICalled",
                json!({"type":kind,"timestamp":at,"executionContextId":context,
                "args":[{"type":"string","value":text}],"stackTrace":{"callFrames":[]}}),
            );
        }
        // Said once, until the thread that carries out commands sees to it.
        if (beside || page.is_leaving()) && !self.leaving.swap(true, Ordering::SeqCst) {
            let _ = self.tell.send(Said::Leaving(self.target.clone()));
        }
        // The page has been written anew: it has loaded again.
        if page.rewritten() {
            let shown = format!("{}-{}", self.target, self.shown.load(Ordering::SeqCst));
            let at = start_time();
            for (name, event) in [
                ("DOMContentLoaded", "Page.domContentEventFired"),
                ("load", "Page.loadEventFired"),
            ] {
                self.event(
                    "Page.lifecycleEvent",
                    json!({"frameId":self.target,"loaderId":shown,"name":name,"timestamp":at}),
                );
                self.event(event, json!({"timestamp":at}));
            }
            lock(&self.traffic).told = false;
        }
        self.say_idle(done);
    }
}

impl Watch for Wire {
    fn before<'a>(
        &'a self,
        request: &'a Request,
        headers: &'a [(String, String)],
    ) -> Pin<Box<dyn Future<Output = (u64, Verdict)> + Send + 'a>> {
        Box::pin(async move {
            let document = request.destination() == Destination::Document;
            let number = self.next.fetch_add(1, Ordering::SeqCst) + 1;
            let load = self.loading.load(Ordering::SeqCst);
            // Once the client knows the page, it may know the frame that is
            // to show a document.
            let shower = request
                .shower()
                .filter(|shower| self.told.load(Ordering::SeqCst) && self.attached(*shower));
            let frame = self.frame_id(shower.map_or(0, |shower| shower.frame));
            let loader = match shower {
                Some(shower) => self.document_id(shower.document),
                None => self.loader_id(),
            };
            // The document's own request goes by the name of its load. So
            // does that of the page a script left for this one, and it is
            // over by now.
            let id = if document {
                self.asked.store(true, Ordering::SeqCst);
                let mut traffic = lock(&self.traffic);
                let left = traffic
                    .going
                    .iter()
                    .find(|(_, request)| request.id == loader);
                let left = left.map(|(number, _)| *number);
                if let Some(left) = left {
                    traffic.going.remove(&left);
                    drop(traffic);
                    let over =
                        json!({"requestId":loader,"timestamp":start_time(),"encodedDataLength":0});
                    self.event("Network.loadingFinished", over);
                }
                loader.clone()
            } else if shower.is_some() {
                loader.clone()
            } else {
                format!("{}.{number}", self.target)
            };
            let going = Going {
                id: id.clone(),
                loader: loader.clone(),
                load,
                frame: frame.clone(),
            };
            lock(&self.traffic).going.insert(number, going);
            let kind = kind(request.destination());
            let added = lock(&self.rules).headers.clone();
            let mut headers = headers.to_vec();
            headers.retain(|(name, _)| !added.iter().any(|(new, _)| new == name));
            headers.extend(added.iter().cloned());
            let mut said = json!({"url":request.url(),"method":request.method(),"headers":header_map(&headers),
                "initialPriority":"High","referrerPolicy":"strict-origin-when-cross-origin"});
            if let Some(data) = request.data() {
                said["hasPostData"] = json!(true);
                said["postData"] = json!(String::from_utf8_lossy(data));
                said["postDataEntries"] = json!([{"bytes":STANDARD.encode(data)}]);
            }
            let wall = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
            self.event(
                "Network.requestWillBeSent",
                json!({"requestId":id,"loaderId":loader,"frameId":frame,
                "documentURL":request.referrer().unwrap_or(request.url()),"timestamp":start_time(),
                "wallTime":wall.map_or(0.0, |t| t.as_secs_f64()),"type":kind,"request":said,
                "redirectHasExtraInfo":false,"initiator":{"type":"other"}}),
            );
            let own = Changes {
                headers: added,
                ..Changes::default()
            };
            if lock(&self.rules)
                .blocked
                .iter()
                .any(|url| stint_net::like(url, request.url()))
            {
                return (number, Verdict::Fail("net::ERR_BLOCKED_BY_CLIENT".into()));
            }
            let held = format!("interception-{id}");
            let Some(answer) = self.held.hold(self, &held, request.url(), kind) else {
                return (number, Verdict::Continue(own));
            };
            self.event(
                "Fetch.requestPaused",
                json!({"requestId":held,"networkId":id,"frameId":frame,
                "resourceType":kind,"request":said}),
            );
            let verdict = match answer.await {
                Ok(Verdict::Continue(mut changes)) => {
                    // What the client says of this one goes first.
                    for (name, value) in own.headers {
                        if !changes.headers.iter().any(|(kept, _)| *kept == name) {
                            changes.headers.push((name, value));
                        }
                    }
                    Verdict::Continue(changes)
                }
                Ok(verdict) => verdict,
                Err(_) => Verdict::Fail("net::ERR_ABORTED".into()),
            };
            (number, verdict)
        })
    }

    fn after(&self, number: u64, request: &Request, ending: Ending<'_>) {
        let kind = kind(request.destination());
        let mut traffic = lock(&self.traffic);
        let Some(Going {
            id,
            loader,
            load,
            frame,
        }) = traffic.going.remove(&number)
        else {
            return;
        };
        if matches!(ending, Ending::Answered { lasting: false, .. }) {
            let going = Going {
                id: id.clone(),
                loader: loader.clone(),
                load,
                frame: frame.clone(),
            };
            traffic.going.insert(number, going);
        } else if load == self.loading.load(Ordering::SeqCst) {
            traffic.quiet = Some(Instant::now());
        }
        drop(traffic);
        let (url, status, headers) = match ending {
            Ending::Failed(error) => {
                let why = error.to_string();
                // Those with a name of their own go by it.
                let why = why.find("net::ERR_").map_or(&*why, |at| &why[at..]);
                self.event(
                    "Network.loadingFailed",
                    json!({"requestId":id,"timestamp":start_time(),"type":kind,
                    "errorText":why,"canceled":why.contains("ERR_ABORTED")}),
                );
                return;
            }
            Ending::Answered {
                url,
                status,
                headers,
                ..
            } => {
                if request.destination() == Destination::Document
                    && stint_core::loader::is_file(status, |name| {
                        let mut found = headers.iter().filter(|(key, _)| key == name);
                        found.next().map(|(_, value)| &**value)
                    })
                {
                    self.saving.store(true, Ordering::SeqCst);
                }
                (url, status, headers)
            }
            Ending::Finished(body) => {
                if let Some(body) = body {
                    self.keep(&id, body);
                }
                // As in Chrome, going to a file is given up for saving it.
                if request.destination() == Destination::Document
                    && self.saving.swap(false, Ordering::SeqCst)
                {
                    self.event(
                        "Network.loadingFailed",
                        json!({"requestId":id,"timestamp":start_time(),"type":kind,
                        "errorText":"net::ERR_ABORTED","canceled":true}),
                    );
                    return;
                }
                self.event(
                    "Network.loadingFinished",
                    json!({"requestId":id,"timestamp":start_time(),
                    "encodedDataLength":body.map_or(0, Bytes::len)}),
                );
                return;
            }
        };
        if !same(url, request.url()) {
            // Where the redirects led, which the client that followed them
            // does not say one by one.
            let said = json!({"url":url,"method":"GET","headers":{},"initialPriority":"High",
                "referrerPolicy":"strict-origin-when-cross-origin"});
            self.event("Network.requestWillBeSent", json!({"requestId":id,"loaderId":loader,"frameId":frame,
                "documentURL":url,"timestamp":start_time(),"wallTime":0,"type":kind,"request":said,
                "redirectHasExtraInfo":false,"initiator":{"type":"other"},"redirectResponse":{"url":request.url(),
                "status":302,"statusText":"Found","headers":{"location":url},"mimeType":"","charset":"",
                "connectionReused":false,"connectionId":0,"encodedDataLength":0,"securityState":"neutral"}}));
            // A client that is asked about requests expects to be asked about
            // this one too, though it is over.
            let held = format!("interception-{id}-redirect");
            if self.held.hold(self, &held, url, kind).is_some() {
                self.event(
                    "Fetch.requestPaused",
                    json!({"requestId":held,"networkId":id,"frameId":frame,
                    "resourceType":kind,"request":said}),
                );
            }
        }
        let content = headers.iter().find(|(name, _)| name == "content-type");
        let mime = content.and_then(|(_, value)| value.split(';').next());
        self.event("Network.responseReceived", json!({"requestId":id,"loaderId":loader,"frameId":frame,
            "timestamp":start_time(),"type":kind,"hasExtraInfo":false,"response":{"url":url,"status":status,
            "statusText":"","headers":header_map(headers),"mimeType":mime.unwrap_or(""),"charset":"",
            "connectionReused":false,"connectionId":0,"encodedDataLength":0,"securityState":"neutral"}}));
    }
}
