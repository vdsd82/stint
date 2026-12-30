//! JSON transport on this machine's own address. One bounded request per
//! connection, each on a thread of its own, and no CORS.
use crate::{
    mcp, query,
    service::{Failure, Reply, Service},
    tab::Tab,
    webdriver,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    hash::BuildHasher,
    io::{self, Read, Write},
    net::{TcpListener, TcpStream},
    process::ExitCode,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

/// Connections looked after at once. Past them, clients are told to wait.
const MAX_CONNECTIONS: usize = 64;

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What clients open and come back to, by its ID. Requests for one wait
/// for each other, and for nobody else.
pub struct Sessions<T> {
    limit: usize,
    open: Mutex<HashMap<String, Arc<Mutex<T>>>>,
}
impl<T> Sessions<T> {
    pub fn new(limit: usize) -> Self {
        Self {
            limit,
            open: Mutex::default(),
        }
    }
    /// The new session's ID, unless there are too many.
    pub fn open(&self, make: impl FnOnce() -> T) -> Option<String> {
        let mut open = lock(&self.open);
        if open.len() >= self.limit {
            return None;
        }
        let id = session_id();
        open.insert(id.clone(), Arc::new(Mutex::new(make())));
        Some(id)
    }
    pub fn get(&self, id: &str) -> Option<Arc<Mutex<T>>> {
        lock(&self.open).get(id).cloned()
    }
    pub fn close(&self, id: &str) -> bool {
        lock(&self.open).remove(id).is_some()
    }
    pub fn full(&self) -> bool {
        lock(&self.open).len() >= self.limit
    }
    pub fn list(&self) -> Vec<(String, Arc<Mutex<T>>)> {
        let open = lock(&self.open);
        let mut list: Vec<_> = open.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        list.sort_by(|a, b| a.0.cmp(&b.0));
        list
    }
}

pub fn serve(port: u16, token: Option<String>) -> ExitCode {
    let listener = match TcpListener::bind(("127.0.0.1", port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("stint: {e}");
            return ExitCode::FAILURE;
        }
    };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let server = Arc::new(Server {
        io: runtime.handle().clone(),
        token: token.filter(|token| !token.is_empty()),
        drivers: Sessions::new(32),
        agents: Sessions::new(32),
        service: Service::new(runtime.handle()),
    });
    eprintln!(
        "Stint listening on http://{}",
        listener.local_addr().unwrap()
    );
    let open = Arc::new(AtomicUsize::new(0));
    for mut stream in listener.incoming().flatten() {
        if open.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
            open.fetch_sub(1, Ordering::SeqCst);
            let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
            let busy = Failure::busy("Too many connections. Try again in a moment");
            let _ = send(&mut stream, busy.status, busy.json(), None);
            continue;
        }
        let (server, open) = (server.clone(), open.clone());
        std::thread::spawn(move || {
            /// Counts the connection out, whatever became of it.
            struct Leaving(Arc<AtomicUsize>);
            impl Drop for Leaving {
                fn drop(&mut self) {
                    self.0.fetch_sub(1, Ordering::SeqCst);
                }
            }
            let _leaving = Leaving(open);
            if let Err(e) = server.handle(&mut stream) {
                let error = Failure::invalid(e.to_string()).json();
                let _ = send(&mut stream, 400, error, None);
            }
        });
    }
    ExitCode::SUCCESS
}

fn send(stream: &mut TcpStream, status: u16, body: Value, session: Option<&str>) -> io::Result<()> {
    let data = if status == 202 || status == 204 {
        String::new()
    } else {
        body.to_string()
    };
    answer(stream, status, "application/json", data.as_bytes(), session)
}

fn answer(
    stream: &mut TcpStream,
    status: u16,
    mime: &str,
    data: &[u8],
    session: Option<&str>,
) -> io::Result<()> {
    let mut header = session.map_or_else(String::new, |id| format!("Mcp-Session-Id: {id}\r\n"));
    let reason = match status {
        200 => "OK",
        202 => "Accepted",
        204 => "No Content",
        401 => {
            header.push_str("WWW-Authenticate: Bearer\r\n");
            "Unauthorized"
        }
        404 => "Not Found",
        405 => "Method Not Allowed",
        503 => {
            header.push_str("Retry-After: 1\r\n");
            "Service Unavailable"
        }
        _ => "Error",
    };
    write!(
        stream,
        "HTTP/1.1 {status} {reason}\r\n{header}Content-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        data.len()
    )?;
    stream.write_all(data)
}
pub fn session_id() -> String {
    let random = std::collections::hash_map::RandomState::new();
    format!("{:016x}{:016x}", random.hash_one(0), random.hash_one(1))
}

/// Whether two texts are the same, taking as long to say so wherever they
/// differ.
fn same(a: &str, b: &str) -> bool {
    let differ = a
        .bytes()
        .zip(b.bytes())
        .fold(0, |all, (a, b)| all | (a ^ b));
    a.len() == b.len() && std::hint::black_box(differ) == 0
}

struct Server {
    io: tokio::runtime::Handle,
    /// What a client has to know, if it was started with one.
    token: Option<String>,
    drivers: Sessions<webdriver::Driver>,
    agents: Sessions<Tab>,
    service: Service,
}
impl Server {
    fn handle(&self, stream: &mut TcpStream) -> io::Result<()> {
        stream.set_read_timeout(Some(Duration::from_secs(3)))?;
        stream.set_write_timeout(Some(Duration::from_secs(10)))?;
        let mut buf = [0u8; 16384];
        let mut used = 0;
        let mut headers = [httparse::EMPTY_HEADER; 64];
        let mut req = httparse::Request::new(&mut headers);
        let start = std::time::Instant::now();
        let end = loop {
            let n = stream.read(&mut buf[used..])?;
            if n == 0 || start.elapsed() > Duration::from_secs(5) {
                return Ok(());
            }
            used += n;
            if let Some(i) = buf[..used].windows(4).position(|w| w == b"\r\n\r\n") {
                break i + 4;
            }
        };
        if !req
            .parse(&buf[..end])
            .map_err(io::Error::other)?
            .is_complete()
        {
            return Ok(());
        }
        let header = |key: &str| {
            req.headers
                .iter()
                .find(|h| h.name.eq_ignore_ascii_case(key))
                .and_then(|h| std::str::from_utf8(h.value).ok())
        };
        // By any other name, it is a web page that has the browser ask.
        let addr = stream.local_addr()?;
        let named = [addr.to_string(), format!("localhost:{}", addr.port())];
        if !header("host").is_some_and(|host| named.iter().any(|name| name == host))
            || req.headers.iter().any(|h| {
                h.name.eq_ignore_ascii_case("origin")
                    || h.name.eq_ignore_ascii_case("transfer-encoding")
            })
        {
            return send(stream, 403, Value::Null, None);
        }
        if let Some(token) = &self.token {
            let given = header("authorization").unwrap_or("");
            let given = given
                .split_once(' ')
                .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"));
            if !given.is_some_and(|(_, given)| same(given.trim(), token)) {
                let error = json!({"error":"Send the token this server was started with, as Authorization: Bearer","code":"unauthorized"});
                return send(stream, 401, error, None);
            }
        }
        let size = header("content-length")
            .unwrap_or("0")
            .parse::<usize>()
            .map_err(io::Error::other)?;
        if size > 2 * 1024 * 1024 {
            let error = json!({"error":"A request may hold 2 MiB","code":"too_large"});
            return send(stream, 413, error, None);
        }
        let mut body = vec![0u8; size];
        let received = (used - end).min(size);
        body[..received].copy_from_slice(&buf[end..end + received]);
        stream.read_exact(&mut body[received..])?;
        let data: Value = if body.is_empty() {
            json!({})
        } else {
            serde_json::from_slice(&body)?
        };
        let path = req.path.unwrap_or("");
        let method = req.method.unwrap_or("");
        if let Some(route) = path.strip_prefix("/v1/") {
            let accept = header("accept").unwrap_or("");
            return match self.service.dispatch(method, route, data, accept) {
                Reply::Json(status, value) => send(stream, status, value, None),
                Reply::Bytes(mime, bytes) => answer(stream, 200, mime, &bytes, None),
            };
        }
        if path == "/mcp" {
            let key = header("mcp-session-id").unwrap_or("");
            if method == "DELETE" {
                self.agents.close(key);
                return send(stream, 204, Value::Null, None);
            }
            if method != "POST" {
                return send(stream, 405, Value::Null, None);
            }
            let new = data["method"] == "initialize";
            let id = if new {
                let tab = || Tab::new(&self.io, Default::default());
                let Some(id) = self.agents.open(tab) else {
                    return send(stream, 429, Value::Null, None);
                };
                id
            } else {
                key.into()
            };
            let Some(tab) = self.agents.get(&id) else {
                return send(stream, 404, Value::Null, None);
            };
            let result = mcp::respond(&mut lock(&tab), &data);
            return match result {
                Some(result) => send(stream, 200, result, new.then_some(id.as_str())),
                None => send(stream, 202, Value::Null, None),
            };
        }
        if path == "/fetch" && method == "POST" {
            let mut tab = Tab::new(&self.io, Default::default());
            let result = tab.load(data["url"].as_str().unwrap_or("")).and_then(|()| {
                query::read(
                    &tab,
                    data["format"].as_str().unwrap_or("text"),
                    data["selector"].as_str(),
                )
            });
            return match result {
                Ok(text) => send(
                    stream,
                    200,
                    json!({"status":tab.status,"url":tab.url,"content":text}),
                    None,
                ),
                Err(message) => send(stream, 400, json!({"error":message}), None),
            };
        }
        let (status, result) = webdriver::dispatch(&self.io, &self.drivers, method, path, &data);
        send(stream, status, json!({"value":result}), None)
    }
}
