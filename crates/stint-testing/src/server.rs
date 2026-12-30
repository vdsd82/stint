//! A local HTTP server for tests. Everything is served from memory on
//! 127.0.0.1, so tests never touch the network and never need fixtures on
//! disk.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

use crate::pages;

/// What the server answers for one path.
#[derive(Clone, Debug)]
pub enum Route {
    /// A body with a content type, sent with `Content-Length`.
    Body {
        content_type: &'static str,
        body: Vec<u8>,
        status: u16,
    },
    /// A body sent in chunks, each after a delay in milliseconds.
    Chunked {
        content_type: &'static str,
        chunks: Vec<(u64, Vec<u8>)>,
    },
    /// The request headers the server saw, one `name: value` per line, sorted.
    EchoHeaders,
    /// A redirect to `location`.
    Redirect { location: String, status: u16 },
    /// A body with no content type at all, sent with `Content-Length`.
    Untyped { body: Vec<u8> },
    /// Answer with `Set-Cookie: cookie` and the request headers as
    /// [`Route::EchoHeaders`] reports them.
    SetCookie { cookie: String },
    /// Answer with the request: its method and path, its headers sorted, an
    /// empty line, and its body.
    EchoRequest,
    /// [`Route::EchoRequest`], with these response headers.
    EchoWith {
        headers: Vec<(&'static str, String)>,
    },
    /// A body with a content type and more headers, sent with
    /// `Content-Length`: a document that says of itself where it may be
    /// shown, for one.
    With {
        content_type: &'static str,
        body: Vec<u8>,
        headers: Vec<(&'static str, String)>,
    },
    /// What the handler answers: for a server that keeps state.
    Answer {
        content_type: &'static str,
        handler: Handler,
    },
    /// Wait, then answer 200 with an empty body.
    Delay { milliseconds: u64 },
    /// The file at the request's path under `root`, typed by its
    /// extension. A directory answers with its `index.html`.
    Directory { root: PathBuf },
}

/// Answers a request, given as `METHOD path`, its headers with their names in
/// lower case, and its body, with a status and a text.
#[derive(Clone)]
pub struct Handler(Arc<Answers>);

type Answers = dyn Fn(&str, &[(String, String)], &str) -> (u16, String) + Send + Sync;

impl std::fmt::Debug for Handler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Handler(..)")
    }
}

impl Route {
    pub fn answer(
        handler: impl Fn(&str, &[(String, String)], &str) -> (u16, String) + Send + Sync + 'static,
    ) -> Self {
        Self::Answer {
            content_type: "text/plain",
            handler: Handler(Arc::new(handler)),
        }
    }

    /// The same answers, as another content type.
    pub fn typed(mut self, as_type: &'static str) -> Self {
        if let Self::Answer { content_type, .. } = &mut self {
            *content_type = as_type;
        }
        self
    }

    pub fn html(body: &str) -> Self {
        Self::Body {
            content_type: "text/html; charset=utf-8",
            body: body.as_bytes().to_vec(),
            status: 200,
        }
    }

    /// An HTML document sent with more headers.
    pub fn html_with(body: &str, headers: &[(&'static str, String)]) -> Self {
        Self::With {
            content_type: "text/html; charset=utf-8",
            body: body.as_bytes().to_vec(),
            headers: headers.to_vec(),
        }
    }

    pub fn script(body: &str) -> Self {
        Self::Body {
            content_type: "text/javascript; charset=utf-8",
            body: body.as_bytes().to_vec(),
            status: 200,
        }
    }

    pub fn text(content_type: &'static str, body: &str) -> Self {
        Self::Body {
            content_type,
            body: body.as_bytes().to_vec(),
            status: 200,
        }
    }

    pub fn status(status: u16, body: &str) -> Self {
        Self::Body {
            content_type: "text/plain; charset=utf-8",
            body: body.as_bytes().to_vec(),
            status,
        }
    }
}

/// The running server. It stops when dropped.
pub struct FixtureServer {
    address: std::net::SocketAddr,
    stop: Option<oneshot::Sender<()>>,
}

impl std::fmt::Debug for FixtureServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FixtureServer")
            .field("address", &self.address)
            .finish_non_exhaustive()
    }
}

impl FixtureServer {
    /// Start serving `routes` on a random port of 127.0.0.1.
    pub async fn start(routes: Vec<(&str, Route)>) -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let routes = Arc::new(
            routes
                .into_iter()
                .map(|(path, route)| (path.to_owned(), route))
                .collect::<HashMap<_, _>>(),
        );
        let (stop, stopped) = oneshot::channel::<()>();
        let mut stopped = Box::pin(stopped);
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let Ok((stream, _)) = accepted else { break };
                        let routes = Arc::clone(&routes);
                        tokio::spawn(serve_connection(stream, routes));
                    },
                    _ = stopped.as_mut() => break,
                }
            }
        });
        Ok(Self {
            address,
            stop: Some(stop),
        })
    }

    /// Start with the standard pages in [`pages`] and their scripts.
    pub async fn standard() -> std::io::Result<Self> {
        Self::start(pages::routes()).await
    }

    /// The base URL, `http://127.0.0.1:PORT`.
    pub fn base(&self) -> String {
        format!("http://{}", self.address)
    }

    /// `self.base()` followed by `path`.
    pub fn url(&self, path: &str) -> String {
        format!("{}{}", self.base(), path)
    }

    /// Stop the server. Dropping it does the same.
    pub fn stop(mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

struct Request {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

/// Read one request head. `Ok(None)` when the client closed the connection.
async fn read_request(stream: &mut TcpStream) -> std::io::Result<Option<Request>> {
    let mut buffer = Vec::with_capacity(1024);
    let mut chunk = [0u8; 2048];
    loop {
        if let Some(end) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buffer[..end]).into_owned();
            let mut lines = head.split("\r\n");
            let mut first = lines.next().unwrap_or_default().split(' ');
            let method = first.next().unwrap_or_default().to_owned();
            let path = first.next().unwrap_or_default().to_owned();
            let headers: Vec<(String, String)> = lines
                .filter_map(|line| line.split_once(':'))
                .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
                .collect();
            let length = headers
                .iter()
                .find(|(name, _)| name == "content-length")
                .and_then(|(_, value)| value.parse().ok())
                .unwrap_or(0);
            let mut body = buffer.split_off(end + 4);
            while body.len() < length {
                let read = stream.read(&mut chunk).await?;
                if read == 0 {
                    return Ok(None);
                }
                body.extend_from_slice(&chunk[..read]);
            }
            return Ok(Some(Request {
                method,
                path,
                headers,
                body,
            }));
        }
        let read = stream.read(&mut chunk).await?;
        if read == 0 {
            return Ok(None);
        }
        buffer.extend_from_slice(&chunk[..read]);
        if buffer.len() > 64 * 1024 {
            return Err(std::io::Error::other("request head too large"));
        }
    }
}

async fn serve_connection(mut stream: TcpStream, routes: Arc<HashMap<String, Route>>) {
    let _ = stream.set_nodelay(true);
    while let Ok(Some(request)) = read_request(&mut stream).await {
        let path = request.path.split('?').next().unwrap_or_default();
        // A route by path, or else the directory route, which serves them all.
        let route = routes.get(path).or_else(|| {
            routes
                .values()
                .find(|route| matches!(route, Route::Directory { .. }))
        });
        let Some(route) = route else {
            let headers = [("content-type".to_owned(), "text/plain".to_owned())];
            if write(&mut stream, 404, &headers, b"not found", false)
                .await
                .is_err()
            {
                break;
            }
            continue;
        };
        let open = match route {
            Route::Body {
                content_type,
                body,
                status,
            } => {
                let headers = [("content-type".to_owned(), (*content_type).to_owned())];
                write(&mut stream, *status, &headers, body, false)
                    .await
                    .is_ok()
            }
            Route::Untyped { body } => write(&mut stream, 200, &[], body, false).await.is_ok(),
            Route::Chunked {
                content_type,
                chunks,
            } => {
                let headers = [("content-type".to_owned(), (*content_type).to_owned())];
                if head(&mut stream, 200, &headers, true).await.is_err() {
                    break;
                }
                let mut open = true;
                for (delay, chunk) in chunks {
                    tokio::time::sleep(std::time::Duration::from_millis(*delay)).await;
                    let frame = format!("{:x}\r\n", chunk.len());
                    let sent = stream.write_all(frame.as_bytes()).await.is_ok()
                        && stream.write_all(chunk).await.is_ok()
                        && stream.write_all(b"\r\n").await.is_ok()
                        && stream.flush().await.is_ok();
                    if !sent {
                        open = false;
                        break;
                    }
                }
                open && stream.write_all(b"0\r\n\r\n").await.is_ok()
            }
            Route::EchoHeaders => {
                let mut lines: Vec<_> = request
                    .headers
                    .iter()
                    .map(|(name, value)| format!("{name}:{value}"))
                    .collect();
                lines.sort();
                let body = lines.join("\n");
                let headers = [
                    (
                        "content-type".to_owned(),
                        "text/plain; charset=utf-8".to_owned(),
                    ),
                    ("cache-control".to_owned(), "no-store".to_owned()),
                ];
                write(&mut stream, 200, &headers, body.as_bytes(), false)
                    .await
                    .is_ok()
            }
            Route::EchoRequest | Route::EchoWith { .. } => {
                let mut lines: Vec<_> = request
                    .headers
                    .iter()
                    .map(|(name, value)| format!("{name}:{value}"))
                    .collect();
                lines.sort();
                let body = format!(
                    "{} {}\n{}\n\n{}",
                    request.method,
                    request.path,
                    lines.join("\n"),
                    String::from_utf8_lossy(&request.body)
                );
                let mut headers = vec![(
                    "content-type".to_owned(),
                    "text/plain; charset=utf-8".to_owned(),
                )];
                if let Route::EchoWith { headers: more } = route {
                    headers.extend(
                        more.iter()
                            .map(|(name, value)| ((*name).to_owned(), value.clone())),
                    );
                }
                write(&mut stream, 200, &headers, body.as_bytes(), false)
                    .await
                    .is_ok()
            }
            Route::Redirect { location, status } => {
                let headers = [("location".to_owned(), location.clone())];
                write(&mut stream, *status, &headers, b"", false)
                    .await
                    .is_ok()
            }
            Route::SetCookie { cookie } => {
                let mut lines: Vec<_> = request
                    .headers
                    .iter()
                    .map(|(name, value)| format!("{name}:{value}"))
                    .collect();
                lines.sort();
                let headers = [
                    (
                        "content-type".to_owned(),
                        "text/plain; charset=utf-8".to_owned(),
                    ),
                    ("set-cookie".to_owned(), cookie.clone()),
                ];
                write(
                    &mut stream,
                    200,
                    &headers,
                    lines.join("\n").as_bytes(),
                    false,
                )
                .await
                .is_ok()
            }
            Route::With {
                content_type,
                body,
                headers: more,
            } => {
                let mut headers = vec![(("content-type").to_owned(), (*content_type).to_owned())];
                headers.extend(
                    more.iter()
                        .map(|(name, value)| ((*name).to_owned(), value.clone())),
                );
                write(&mut stream, 200, &headers, body, false).await.is_ok()
            }
            Route::Answer {
                content_type,
                handler: Handler(answer),
            } => {
                let line = format!("{} {}", request.method, request.path);
                let body = String::from_utf8_lossy(&request.body).into_owned();
                let (answer, headers) = (Arc::clone(answer), request.headers.clone());
                // One that waits is not to hold up the requests of others.
                let answered =
                    tokio::task::spawn_blocking(move || answer(&line, &headers, &body)).await;
                let Ok((status, body)) = answered else {
                    return;
                };
                let headers = [("content-type".to_owned(), (*content_type).to_owned())];
                write(&mut stream, status, &headers, body.as_bytes(), false)
                    .await
                    .is_ok()
            }
            Route::Delay { milliseconds } => {
                tokio::time::sleep(std::time::Duration::from_millis(*milliseconds)).await;
                write(&mut stream, 200, &[], b"", false).await.is_ok()
            }
            Route::Directory { root } => serve_file(&mut stream, root, path).await,
        };
        if !open {
            break;
        }
    }
    let _ = stream.shutdown().await;
}

/// Answer with the file a request's path names under `root`.
async fn serve_file(stream: &mut TcpStream, root: &Path, path: &str) -> bool {
    let not_found = [("content-type".to_owned(), "text/plain".to_owned())];
    let Some(file) = under(root, path) else {
        return write(stream, 404, &not_found, b"not found", false)
            .await
            .is_ok();
    };
    let file = if file.is_dir() {
        file.join("index.html")
    } else {
        file
    };
    match tokio::fs::read(&file).await {
        Ok(bytes) => {
            let content_type = content_type(
                file.extension()
                    .and_then(|extension| extension.to_str())
                    .unwrap_or_default(),
            );
            let headers = [("content-type".to_owned(), content_type.to_owned())];
            write(stream, 200, &headers, &bytes, false).await.is_ok()
        }
        Err(_) => write(stream, 404, &not_found, b"not found", false)
            .await
            .is_ok(),
    }
}

/// The path under `root` that a request's path names, or `None` when it
/// would lead out of it.
fn under(root: &Path, path: &str) -> Option<PathBuf> {
    let mut file = root.to_path_buf();
    for segment in path.split(['/', '\\']) {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." || segment.contains('\0') {
            return None;
        }
        file.push(segment);
    }
    Some(file)
}

/// The content type of a file name's extension.
fn content_type(extension: &str) -> &'static str {
    match extension.to_ascii_lowercase().as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "txt" | "text" => "text/plain; charset=utf-8",
        "xml" => "application/xml",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "wasm" => "application/wasm",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
}

async fn write(
    stream: &mut TcpStream,
    status: u16,
    headers: &[(String, String)],
    body: &[u8],
    chunked: bool,
) -> std::io::Result<()> {
    let mut all: Vec<(String, String)> = headers.to_vec();
    if !chunked {
        all.push(("content-length".to_owned(), body.len().to_string()));
    }
    head(stream, status, &all, chunked).await?;
    stream.write_all(body).await?;
    stream.flush().await
}

async fn head(
    stream: &mut TcpStream,
    status: u16,
    headers: &[(String, String)],
    chunked: bool,
) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        204 => "No Content",
        301 => "Moved Permanently",
        302 => "Found",
        304 => "Not Modified",
        403 => "Forbidden",
        404 => "Not Found",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        _ => "OK",
    };
    let mut out = format!("HTTP/1.1 {status} {reason}\r\n");
    for (name, value) in headers {
        out.push_str(&format!("{name}: {value}\r\n"));
    }
    if chunked {
        out.push_str("transfer-encoding: chunked\r\n");
    }
    out.push_str("connection: keep-alive\r\n\r\n");
    stream.write_all(out.as_bytes()).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One response, fully read.
    struct Answer {
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    }

    impl Answer {
        fn header(&self, name: &str) -> Option<&str> {
            self.headers
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.as_str())
        }

        fn text(&self) -> String {
            String::from_utf8_lossy(&self.body).into_owned()
        }
    }

    /// Read more bytes into `buffer`.
    async fn read_more(stream: &mut TcpStream, buffer: &mut Vec<u8>) {
        let mut chunk = [0u8; 4096];
        let read = stream.read(&mut chunk).await.unwrap();
        assert!(read > 0, "connection closed mid-response");
        buffer.extend_from_slice(&chunk[..read]);
    }

    /// A minimal HTTP/1.1 client: it reads exactly one response.
    async fn get(address: std::net::SocketAddr, path: &str, extra: &[(&str, &str)]) -> Answer {
        let mut stream = TcpStream::connect(address).await.unwrap();
        let mut request = format!("GET {path} HTTP/1.1\r\nHost: host\r\n");
        for (name, value) in extra {
            request.push_str(&format!("{name}: {value}\r\n"));
        }
        request.push_str("\r\n");
        stream.write_all(request.as_bytes()).await.unwrap();

        let mut buffer = Vec::new();
        let head_end = loop {
            if let Some(at) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
                break at + 4;
            }
            read_more(&mut stream, &mut buffer).await;
        };
        let head = String::from_utf8_lossy(&buffer[..head_end]).into_owned();
        let mut lines = head.split("\r\n");
        let status: u16 = lines
            .next()
            .unwrap()
            .split(' ')
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        let headers: Vec<(String, String)> = lines
            .filter_map(|line| line.split_once(':'))
            .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
            .collect();
        let mut body = buffer[head_end..].to_vec();
        let length = headers
            .iter()
            .find(|(name, _)| name == "content-length")
            .and_then(|(_, value)| value.parse::<usize>().ok());
        match length {
            Some(length) => {
                while body.len() < length {
                    read_more(&mut stream, &mut body).await;
                }
                body.truncate(length);
            }
            None => {
                while !body.ends_with(b"0\r\n\r\n") {
                    read_more(&mut stream, &mut body).await;
                }
                body = dechunk(&body);
            }
        }
        Answer {
            status,
            headers,
            body,
        }
    }

    /// Decode a chunked body.
    fn dechunk(data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut rest = data;
        loop {
            let line_end = rest.windows(2).position(|w| w == b"\r\n").unwrap();
            let size =
                usize::from_str_radix(std::str::from_utf8(&rest[..line_end]).unwrap().trim(), 16)
                    .unwrap();
            rest = &rest[line_end + 2..];
            if size == 0 {
                return out;
            }
            out.extend_from_slice(&rest[..size]);
            rest = &rest[size + 2..];
        }
    }

    #[tokio::test]
    async fn serves_bodies_with_their_status() {
        let server = FixtureServer::start(vec![
            ("/page", Route::html("<p>hi</p>")),
            ("/gone", Route::status(410, "gone")),
        ])
        .await
        .unwrap();
        let page = get(server.address, "/page", &[]).await;
        assert_eq!(page.status, 200);
        assert_eq!(
            page.header("content-type"),
            Some("text/html; charset=utf-8")
        );
        assert_eq!(page.text(), "<p>hi</p>");
        let gone = get(server.address, "/gone", &[]).await;
        assert_eq!(gone.status, 410);
        assert_eq!(gone.text(), "gone");
        server.stop();
    }

    #[tokio::test]
    async fn echoes_request_headers_in_lower_case() {
        let server = FixtureServer::start(vec![("/headers", Route::EchoHeaders)])
            .await
            .unwrap();
        let answer = get(server.address, "/headers?x=1", &[("X-Probe", "one")]).await;
        let text = answer.text();
        assert!(text.contains("x-probe:one"), "{text}");
        assert!(text.contains("host:host"), "{text}");
        assert_eq!(answer.header("cache-control"), Some("no-store"));
        server.stop();
    }

    #[tokio::test]
    async fn redirects_and_streams_chunks() {
        let server = FixtureServer::start(vec![
            (
                "/hop",
                Route::Redirect {
                    location: "/page".to_owned(),
                    status: 302,
                },
            ),
            (
                "/stream",
                Route::Chunked {
                    content_type: "text/plain",
                    chunks: vec![(0, b"<p>".to_vec()), (15, b"hi</p>".to_vec())],
                },
            ),
        ])
        .await
        .unwrap();
        let hop = get(server.address, "/hop", &[]).await;
        assert_eq!(hop.status, 302);
        assert_eq!(hop.header("location"), Some("/page"));
        let stream = get(server.address, "/stream", &[]).await;
        assert_eq!(stream.text(), "<p>hi</p>");
        server.stop();
    }

    #[tokio::test]
    async fn a_directory_is_served_by_request_path() {
        let root = std::env::temp_dir().join(format!("stint-{}", std::process::id()));
        std::fs::create_dir_all(root.join("site/sub")).unwrap();
        std::fs::write(root.join("site/index.html"), "<p>home</p>").unwrap();
        std::fs::write(root.join("site/sub/page.html"), "<p>page</p>").unwrap();
        std::fs::write(root.join("secret.txt"), "secret").unwrap();
        let server = FixtureServer::start(vec![(
            "/",
            Route::Directory {
                root: root.join("site"),
            },
        )])
        .await
        .unwrap();
        let home = get(server.address, "/", &[]).await;
        assert_eq!(home.status, 200);
        assert_eq!(home.text(), "<p>home</p>");
        assert_eq!(
            home.header("content-type"),
            Some("text/html; charset=utf-8")
        );
        let page = get(server.address, "/sub/page.html", &[]).await;
        assert_eq!(page.text(), "<p>page</p>");
        // Nothing above the root, whatever the path says.
        for escape in [
            "/../secret.txt",
            "/sub/../../secret.txt",
            "/..%2Fsecret.txt",
            "/sub/../index.html",
        ] {
            let answer = get(server.address, escape, &[]).await;
            assert_eq!(answer.status, 404, "{escape}");
        }
        let missing = get(server.address, "/sub", &[]).await;
        assert_eq!(missing.status, 404, "a directory with no index");
        std::fs::remove_dir_all(&root).unwrap();
        server.stop();
    }

    #[tokio::test]
    async fn unknown_paths_are_not_found() {
        let server = FixtureServer::standard().await.unwrap();
        let missing = get(server.address, "/nope", &[]).await;
        assert_eq!(missing.status, 404);
        let known = get(server.address, "/pages/inline-script", &[]).await;
        assert!(known.text().contains("before"));
        server.stop();
    }
}
