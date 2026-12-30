//! Origin-bearing sockets. Only bounded message queues cross the isolate boundary.
//! Dropping the world disconnects both queues and stops the I/O loop.
use crate::interop::{self, Args, Rv};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::json;
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::time::Duration;
use tungstenite::{
    Message,
    client::IntoClientRequest,
    protocol::{CloseFrame, WebSocketConfig},
};
use v8::PinScope;

const LIMIT: usize = 1 << 20;
const TIMEOUT: Duration = Duration::from_secs(4);
/// What a direct connection has to know of the session's own rules.
#[derive(Clone, Debug, Default)]
pub struct SocketRules {
    /// Which addresses it may not be made to.
    pub refused: Option<fn(std::net::IpAddr) -> bool>,
    /// Certificates to trust beside the usual ones, as PEM.
    pub authorities: Option<std::sync::Arc<str>>,
    pub insecure: bool,
}

pub(crate) struct Socket {
    send: SyncSender<Message>,
    events: Receiver<String>,
}

fn connect(
    url: url::Url,
    origin: String,
    protocols: String,
    trust: &SocketRules,
    input: Receiver<Message>,
    output: &SyncSender<String>,
) -> Option<()> {
    let host = url.host_str()?.trim_matches(['[', ']']);
    let base = url::Url::parse(&origin).ok()?;
    let stream = (host, url.port_or_known_default()?)
        .to_socket_addrs()
        .ok()?
        .filter(|addr| {
            let mut resolved = url.clone();
            resolved
                .set_scheme(if url.scheme() == "wss" {
                    "https"
                } else {
                    "http"
                })
                .is_ok()
                && resolved.set_ip_host(addr.ip()).is_ok()
                && crate::resources::refused(&base, &resolved).is_none()
                && !trust.refused.is_some_and(|refused| refused(addr.ip()))
        })
        .take(3)
        .find_map(|addr| TcpStream::connect_timeout(&addr, TIMEOUT).ok())?;
    stream.set_read_timeout(Some(TIMEOUT)).ok()?;
    stream.set_write_timeout(Some(TIMEOUT)).ok()?;
    let control = stream.try_clone().ok()?;
    trait Transport: Read + Write {}
    impl<T: Read + Write> Transport for T {}
    let io: Box<dyn Transport> = if url.scheme() == "wss" {
        use btls::ssl::{SslConnector, SslMethod, SslVerifyMode};
        let mut connector = SslConnector::builder(SslMethod::tls()).ok()?;
        if trust.insecure {
            connector.set_verify(SslVerifyMode::NONE);
        } else if let Some(pem) = &trust.authorities {
            for certificate in btls::x509::X509::stack_from_pem(pem.as_bytes()).ok()? {
                connector.cert_store_mut().add_cert(&certificate).ok()?;
            }
        }
        let connector = connector.build();
        Box::new(connector.connect(host, stream).ok()?)
    } else {
        Box::new(stream)
    };
    let mut req = url.as_str().into_client_request().ok()?;
    req.headers_mut().insert("origin", origin.parse().ok()?);
    if !protocols.is_empty() {
        req.headers_mut()
            .insert("sec-websocket-protocol", protocols.parse().ok()?);
    }
    let config = WebSocketConfig::default()
        .max_frame_size(Some(LIMIT))
        .max_message_size(Some(LIMIT));
    let (mut socket, response) =
        tungstenite::client::client_with_config(req, io, Some(config)).ok()?;
    let protocol = response
        .headers()
        .get("sec-websocket-protocol")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    output.send(json!(["open", protocol]).to_string()).ok()?;
    control
        .set_read_timeout(Some(Duration::from_millis(15)))
        .ok()?;
    loop {
        match input.try_recv() {
            Ok(message) => socket.send(message).ok()?,
            Err(TryRecvError::Disconnected) => return Some(()),
            Err(TryRecvError::Empty) => {}
        }
        let event = match socket.read() {
            Ok(Message::Text(text)) => json!(["text", text.as_str()]),
            Ok(Message::Binary(data)) => json!(["binary", STANDARD.encode(data)]),
            Ok(Message::Close(frame)) => {
                let _ = socket.flush();
                let (code, reason) = frame.map_or((1005, String::new()), |f| {
                    (u16::from(f.code), f.reason.to_string())
                });
                output
                    .send(json!(["close", code, reason]).to_string())
                    .ok()?;
                return Some(());
            }
            Ok(_) => continue,
            Err(tungstenite::Error::Io(e))
                if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
            {
                continue;
            }
            Err(_) => return None,
        };
        output.send(event.to_string()).ok()?;
    }
}

pub(crate) fn bridge<'s>(scope: &mut PinScope<'s, '_>, args: Args<'s>, mut rv: Rv<'s>) {
    interop::run(scope, &mut rv, |scope| {
        let action = interop::string_arg(scope, &args, 0)?;
        let key = interop::string_arg(scope, &args, 1)?;
        let value = interop::string_arg(scope, &args, 2)?;
        if action == "open" {
            let world = interop::world(scope);
            let address = url::Url::parse(&key).ok().filter(|url| {
                let mut http = url.clone();
                let scheme = match url.scheme() {
                    "wss" => "https",
                    "ws" => "http",
                    _ => return false,
                };
                http.set_scheme(scheme).is_ok()
                    && url::Url::parse(&world.origin())
                        .is_ok_and(|base| crate::resources::refused(&base, &http).is_none())
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.fragment().is_none()
            });
            let Some(url) = address.filter(|_| world.sockets.len() < 8 && world.sockets_allowed)
            else {
                return Ok(interop::undefined(scope));
            };
            let origin = world.origin();
            let rules = world.socket_rules.clone();
            drop(world);
            let (send, input) = mpsc::sync_channel(8);
            let (output, events) = mpsc::sync_channel(8);
            std::thread::Builder::new()
                .name("stint-ws".into())
                .spawn(move || {
                    if connect(url, origin, value, &rules, input, &output).is_none() {
                        let _ = output.send(json!(["error"]).to_string());
                    }
                })
                .map_err(|_| interop::throw(scope, "Socket unavailable"))?;
            let mut world = interop::world_mut(scope);
            let id = (0..8).find(|id| !world.sockets.contains_key(id)).unwrap();
            world.sockets.insert(id, Socket { send, events });
            return Ok(interop::string(scope, &id.to_string()));
        }
        let id = key.parse::<usize>().unwrap_or(8);
        let mut world = interop::world_mut(scope);
        let Some(socket) = world.sockets.get(&id) else {
            return Ok(interop::string(scope, r#"["error"]"#));
        };
        if action == "poll" {
            let event = match socket.events.try_recv() {
                Ok(data) => data,
                Err(TryRecvError::Empty) => return Ok(interop::undefined(scope)),
                Err(TryRecvError::Disconnected) => r#"["error"]"#.to_owned(),
            };
            if event.starts_with(r#"["close""#) || event.starts_with(r#"["error""#) {
                world.sockets.remove(&id);
            }
            return Ok(interop::string(scope, &event));
        }
        let message = match action.as_str() {
            "close" => {
                let (code, reason): (u16, String) =
                    serde_json::from_str(&value).map_err(|_| interop::illegal(scope))?;
                Message::Close(Some(CloseFrame {
                    code: code.into(),
                    reason: reason.into(),
                }))
            }
            "binary" if value.len() <= LIMIT * 2 => Message::binary(
                STANDARD
                    .decode(value)
                    .map_err(|_| interop::illegal(scope))?,
            ),
            _ => Message::text(value),
        };
        if message.len() > LIMIT || socket.send.try_send(message).is_err() {
            drop(world);
            return Err(interop::throw(scope, "WebSocket send limit exceeded"));
        }
        Ok(interop::undefined(scope))
    });
}
