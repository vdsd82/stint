//! JSON transport on one address. One bounded request per
//! connection, each on a thread of its own, and no CORS.
use crate::{
    agent::Agent,
    door::{Caller, Door},
    mcp, query,
    service::{Failure, Reply, Service},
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

pub fn serve(listener: TcpListener, door: Door) -> ExitCode {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let server = Arc::new(Server {
        io: runtime.handle().clone(),
        door,
        drivers: Sessions::new(32),
        agents: Sessions::new(32),
        count: Count::default(),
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

/// Answer a request that was not read to its end. Closing with some of it
/// unread may take the answer back before it is seen, so what is still to
/// come is read, for a while.
fn refuse(stream: &mut TcpStream, status: u16, body: Value) -> io::Result<()> {
    send(stream, status, body, None)?;
    stream.shutdown(std::net::Shutdown::Write)?;
    stream.set_read_timeout(Some(Duration::from_millis(500)))?;
    let start = std::time::Instant::now();
    let mut rest = [0u8; 16384];
    while start.elapsed() < Duration::from_secs(2) {
        // It has been answered, whatever becomes of the rest.
        match stream.read(&mut rest) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
    }
    Ok(())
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

/// What was answered so far, by endpoint and status, for `/metrics`.
#[derive(Default)]
struct Count(Mutex<std::collections::BTreeMap<(String, u16), (u64, f64)>>);
impl Count {
    fn add(&self, route: &str, status: u16, took: Duration) {
        // The names there are, and not whatever a client makes up.
        let route = route.split('?').next().unwrap_or("");
        let first = route.split('/').next().unwrap_or("");
        let route = match first {
            _ if crate::service::PAGES.contains(&route) => route,
            "sessions" | "crawl" | "health" | "openapi.json" => first,
            _ => "unknown",
        };
        let mut counts = lock(&self.0);
        let count = counts.entry((route.to_owned(), status)).or_default();
        count.0 += 1;
        count.1 += took.as_secs_f64();
    }
    /// As Prometheus reads it.
    fn told(&self) -> String {
        let counts = lock(&self.0);
        let mut text = String::new();
        for (name, seconds) in [
            ("stint_requests_total", false),
            ("stint_request_seconds_total", true),
        ] {
            text.push_str(&format!("# TYPE {name} counter\n"));
            for ((route, status), (count, took)) in counts.iter() {
                let value = if seconds {
                    format!("{took:.6}")
                } else {
                    count.to_string()
                };
                text.push_str(&format!(
                    "{name}{{endpoint=\"{route}\",status=\"{status}\"}} {value}\n"
                ));
            }
        }
        text
    }
}

struct Server {
    io: tokio::runtime::Handle,
    door: Door,
    drivers: Sessions<webdriver::Driver>,
    agents: Sessions<Agent>,
    count: Count,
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
        let caller = Caller {
            host: header("host"),
            page: header("origin").is_some() || header("transfer-encoding").is_some(),
            authorization: header("authorization"),
            token: None,
        };
        match self.door.admits(&caller, stream.local_addr()?) {
            Ok(()) => {}
            Err(401) => {
                let error = json!({"error":"Send the token this server was started with, as Authorization: Bearer","code":"unauthorized"});
                return refuse(stream, 401, error);
            }
            Err(status) => return refuse(stream, status, Value::Null),
        }
        let size = header("content-length")
            .unwrap_or("0")
            .parse::<usize>()
            .map_err(io::Error::other)?;
        if size > 2 * 1024 * 1024 {
            let error = json!({"error":"A request may hold 2 MiB","code":"too_large"});
            return refuse(stream, 413, error);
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
            let started = std::time::Instant::now();
            let reply = self.service.dispatch(method, route, data, accept);
            let status = match &reply {
                Reply::Json(status, _) => *status,
                Reply::Bytes(..) => 200,
            };
            self.count.add(route, status, started.elapsed());
            return match reply {
                Reply::Json(status, value) => send(stream, status, value, None),
                Reply::Bytes(mime, bytes) => answer(stream, 200, mime, &bytes, None),
            };
        }
        if path == "/metrics" && method == "GET" {
            let mut text = self.count.told();
            for (name, value) in [
                ("stint_webdriver_sessions", self.drivers.list().len()),
                ("stint_mcp_sessions", self.agents.list().len()),
            ]
            .into_iter()
            .chain(self.service.gauges())
            {
                text.push_str(&format!("# TYPE {name} gauge\n{name} {value}\n"));
            }
            let mime = "text/plain; version=0.0.4";
            return answer(stream, 200, mime, text.as_bytes(), None);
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
                let agent = || Agent::new(&self.io, None);
                let Some(id) = self.agents.open(agent) else {
                    return send(stream, 429, Value::Null, None);
                };
                id
            } else {
                key.into()
            };
            let Some(agent) = self.agents.get(&id) else {
                return send(stream, 404, Value::Null, None);
            };
            let result = mcp::respond(&mut lock(&agent), &data);
            return match result {
                Some(result) => send(stream, 200, result, new.then_some(id.as_str())),
                None => send(stream, 202, Value::Null, None),
            };
        }
        if path == "/fetch" && method == "POST" {
            let mut tab = crate::tab::Tab::new(&self.io, Default::default());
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
