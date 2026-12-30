//! A way out for the programs that draw pictures, which load a page's images
//! and fonts themselves: a proxy on this machine that connects to the public
//! internet and nowhere else, for as long as one picture takes.
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream, ToSocketAddrs},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const PATIENCE: Duration = Duration::from_secs(10);

pub struct Relay {
    pub port: u16,
    over: Arc<AtomicBool>,
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.over.store(true, Ordering::SeqCst);
        // Wake it, to find that it is over.
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

impl Relay {
    pub fn start() -> std::io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let port = listener.local_addr()?.port();
        let over = Arc::new(AtomicBool::new(false));
        let ended = over.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                if ended.load(Ordering::SeqCst) {
                    return;
                }
                std::thread::spawn(move || pass(stream));
            }
        });
        Ok(Self { port, over })
    }
}

/// Connect to a public address of this host, if it has one.
fn reach(host: &str, port: u16) -> Option<TcpStream> {
    let host = host.trim_matches(['[', ']']);
    let found = (host, port).to_socket_addrs().ok()?;
    found
        .filter(|address: &SocketAddr| !stint_net::is_private(address.ip()))
        .take(3)
        .find_map(|address| TcpStream::connect_timeout(&address, PATIENCE).ok())
}

/// Carry one connection: a tunnel, or a plain request that names the whole
/// address.
fn pass(mut near: TcpStream) -> Option<()> {
    near.set_read_timeout(Some(PATIENCE)).ok()?;
    let (mut head, started) = (Vec::new(), Instant::now());
    let end = loop {
        let mut chunk = [0; 4096];
        let n = near.read(&mut chunk).ok()?;
        head.extend_from_slice(&chunk[..n]);
        if let Some(end) = head.windows(4).position(|w| w == b"\r\n\r\n") {
            break end + 4;
        }
        if n == 0 || head.len() > 65536 || started.elapsed() > PATIENCE {
            return None;
        }
    };
    let text = String::from_utf8_lossy(&head[..end]).into_owned();
    let (first, rest) = text.split_once("\r\n")?;
    let mut parts = first.split(' ');
    let (method, target) = (parts.next()?, parts.next()?);
    let far = if method == "CONNECT" {
        let (host, port) = target.rsplit_once(':')?;
        port.parse().ok().and_then(|port| reach(host, port))
    } else {
        let url = url::Url::parse(target)
            .ok()
            .filter(|u| u.scheme() == "http");
        url.and_then(|url| {
            let mut far = reach(url.host_str()?, url.port_or_known_default()?)?;
            let path = &url[url::Position::BeforePath..url::Position::AfterQuery];
            // One request a connection: the next may be for another host.
            let rest: String = rest
                .split_inclusive("\r\n")
                .filter(|line| {
                    let name = line.split(':').next().unwrap_or("").to_ascii_lowercase();
                    !matches!(name.as_str(), "connection" | "proxy-connection")
                })
                .collect();
            write!(
                far,
                "{method} {path} HTTP/1.1\r\nConnection: close\r\n{rest}"
            )
            .ok()?;
            Some(far)
        })
    };
    let Some(mut far) = far else {
        let _ = near
            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return None;
    };
    if method == "CONNECT" {
        near.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
            .ok()?;
    }
    far.write_all(&head[end..]).ok()?;
    let (mut from, mut to) = (near.try_clone().ok()?, far.try_clone().ok()?);
    let up = std::thread::spawn(move || {
        let _ = std::io::copy(&mut from, &mut to);
        let _ = to.shutdown(std::net::Shutdown::Write);
    });
    let _ = std::io::copy(&mut far, &mut near);
    let _ = near.shutdown(std::net::Shutdown::Both);
    let _ = up.join();
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_leads_to_nothing_of_this_machine() {
        let secret = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let here = secret.local_addr().unwrap();
        let relay = Relay::start().unwrap();
        for ask in [
            format!("CONNECT {here} HTTP/1.1\r\n\r\n"),
            format!("CONNECT localhost:{} HTTP/1.1\r\n\r\n", here.port()),
            format!("GET http://{here}/ HTTP/1.1\r\nHost: {here}\r\n\r\n"),
            format!(
                "CONNECT [::ffff:127.0.0.1]:{} HTTP/1.1\r\n\r\n",
                here.port()
            ),
        ] {
            let mut stream = TcpStream::connect(("127.0.0.1", relay.port)).unwrap();
            stream.write_all(ask.as_bytes()).unwrap();
            let mut answer = String::new();
            stream.read_to_string(&mut answer).unwrap();
            assert!(answer.starts_with("HTTP/1.1 403"), "{ask}: {answer}");
        }
        secret.set_nonblocking(true).unwrap();
        assert!(secret.accept().is_err(), "nobody came");
    }
}
