//! Loopback JSON transport. One bounded request per connection, no CORS.
use crate::{mcp, query, tab::Tab, webdriver};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    hash::BuildHasher,
    io::{self, Read, Write},
    net::{TcpListener, TcpStream},
    process::ExitCode,
    time::Duration,
};

pub fn serve(port: u16) -> ExitCode {
    let listener = match TcpListener::bind(("127.0.0.1", port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("stint: {e}");
            return ExitCode::FAILURE;
        }
    };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut server = Server {
        io: runtime.handle().clone(),
        drivers: HashMap::new(),
        pages: HashMap::new(),
        sessions: HashMap::new(),
    };
    eprintln!(
        "Stint listening on http://{}",
        listener.local_addr().unwrap()
    );
    for mut stream in listener.incoming().flatten() {
        if let Err(e) = server.handle(&mut stream) {
            let _ = send(&mut stream, 400, json!({"error":e.to_string()}), None);
        }
    }
    ExitCode::SUCCESS
}

fn send(stream: &mut TcpStream, status: u16, body: Value, session: Option<&str>) -> io::Result<()> {
    let data = if status == 202 || status == 204 {
        String::new()
    } else {
        body.to_string()
    };
    let header = session.map_or_else(String::new, |id| format!("Mcp-Session-Id: {id}\r\n"));
    let reason = match status {
        200 => "OK",
        202 => "Accepted",
        204 => "No Content",
        404 => "Not Found",
        405 => "Method Not Allowed",
        _ => "Error",
    };
    write!(
        stream,
        "HTTP/1.1 {status} {reason}\r\n{header}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",
        data.len()
    )
}
pub fn session_id() -> String {
    let random = std::collections::hash_map::RandomState::new();
    format!("{:016x}{:016x}", random.hash_one(0), random.hash_one(1))
}

struct Server {
    io: tokio::runtime::Handle,
    drivers: HashMap<String, webdriver::Driver>,
    sessions: HashMap<String, Tab>,
    pages: HashMap<String, Tab>,
}
impl Server {
    fn handle(&mut self, stream: &mut TcpStream) -> io::Result<()> {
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
        if header("host") != Some(stream.local_addr()?.to_string().as_str())
            || req.headers.iter().any(|h| {
                h.name.eq_ignore_ascii_case("origin")
                    || h.name.eq_ignore_ascii_case("transfer-encoding")
            })
        {
            return send(stream, 403, Value::Null, None);
        }
        let size = header("content-length")
            .unwrap_or("0")
            .parse::<usize>()
            .map_err(io::Error::other)?;
        if size > 2 * 1024 * 1024 {
            return send(stream, 413, Value::Null, None);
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
            let (status, value) =
                crate::service::dispatch(&self.io, &mut self.pages, method, route, data);
            return send(stream, status, value, None);
        }
        if path == "/mcp" {
            let key = header("mcp-session-id").unwrap_or("");
            if method == "DELETE" {
                self.sessions.remove(key);
                return send(stream, 204, Value::Null, None);
            }
            if method != "POST" {
                return send(stream, 405, Value::Null, None);
            }
            let new = data["method"] == "initialize";
            let id = if new {
                if self.sessions.len() >= 32 {
                    return send(stream, 429, Value::Null, None);
                }
                let id = session_id();
                self.sessions
                    .insert(id.clone(), Tab::new(&self.io, Default::default()));
                id
            } else {
                key.into()
            };
            let Some(tab) = self.sessions.get_mut(&id) else {
                return send(stream, 404, Value::Null, None);
            };
            return match mcp::respond(tab, &data) {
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
        let (status, result) =
            webdriver::dispatch(&self.io, &mut self.drivers, method, path, &data);
        send(stream, status, json!({"value":result}), None)
    }
}
