//! Who may talk to a browser that listens: programs of this machine, or,
//! where it was told to listen further, whoever knows its token.
use std::{
    net::{IpAddr, SocketAddr, TcpListener},
    path::PathBuf,
};

use clap::Args;

use crate::browsing::Browsing;

/// The fewest characters of a token that machines elsewhere may try.
const SHORTEST: usize = 16;

/// Where a server listens, and to whom.
#[derive(Args, Clone, Debug)]
pub struct Listen {
    /// The address to listen on. One that other machines can reach takes a
    /// token, and turns on `--block-private-networks`. Nothing here is
    /// encrypted: put a TLS proxy in front of it on any network but your own.
    #[arg(long, value_name = "ADDRESS", default_value = "127.0.0.1")]
    pub host: IpAddr,

    /// Answer only those who send this, as `Authorization: Bearer`.
    /// `STINT_TOKEN` says the same without showing it in the process list.
    #[arg(long)]
    pub token: Option<String>,

    /// Read the token from this file.
    #[arg(long, value_name = "FILE", conflicts_with = "token")]
    pub token_file: Option<PathBuf>,

    /// Let clients elsewhere open pages of this machine and its networks.
    #[arg(long, conflicts_with = "block_private_networks")]
    pub allow_private_networks: bool,
}

/// The rules a connection is let in by.
#[derive(Clone, Debug)]
pub struct Door {
    token: Option<String>,
    /// Whether machines elsewhere may come in.
    open: bool,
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

/// What a client says of itself before it is let in.
#[derive(Default)]
pub struct Caller<'a> {
    pub host: Option<&'a str>,
    /// Whether a web page has the browser ask.
    pub page: bool,
    pub authorization: Option<&'a str>,
    /// A token it could send in no header.
    pub token: Option<&'a str>,
}

impl Listen {
    /// Take the place to listen at, and say who may come.
    pub fn begin(&self, port: u16, browsing: &mut Browsing) -> Result<(TcpListener, Door), String> {
        if browsing.network.har.is_some() {
            return Err("--har is written at the end, which a server has none of. Use it with fetch, query, eval, run, screenshot, pdf or mcp".into());
        }
        let token = match &self.token_file {
            Some(path) => Some(
                std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?,
            ),
            None => self
                .token
                .clone()
                .or_else(|| std::env::var("STINT_TOKEN").ok()),
        };
        let token = token.map(|token| token.trim().to_owned());
        let token = token.filter(|token| !token.is_empty());
        let open = !self.host.is_loopback();
        if open {
            if token.as_ref().is_none_or(|token| token.len() < SHORTEST) {
                return Err(format!(
                    "--host {} lets other machines in: set STINT_TOKEN to at least {SHORTEST} characters",
                    self.host
                ));
            }
            browsing.network.block_private_networks |= !self.allow_private_networks;
        }
        let listener = TcpListener::bind((self.host, port)).map_err(|e| e.to_string())?;
        Ok((listener, Door { token, open }))
    }
}

impl Door {
    /// Whether clients may come from other machines.
    pub fn remote(&self) -> bool {
        self.open
    }

    /// Whether to let a caller in, or the status to turn it away with.
    pub fn admits(&self, caller: &Caller<'_>, here: SocketAddr) -> Result<(), u16> {
        // By any other name, it is a web page that has the browser ask. One
        // of those knows no token, which is what stands guard further out.
        let named = [here.to_string(), format!("localhost:{}", here.port())];
        let known = caller
            .host
            .is_some_and(|host| self.open || named.iter().any(|name| name == host));
        if !known || caller.page {
            return Err(403);
        }
        let Some(token) = &self.token else {
            return Ok(());
        };
        let bearer = caller.authorization.and_then(|given| {
            let (scheme, given) = given.split_once(' ')?;
            scheme.eq_ignore_ascii_case("bearer").then(|| given.trim())
        });
        match bearer.or(caller.token) {
            Some(given) if same(given, token) => Ok(()),
            _ => Err(401),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_those_who_know_the_way_in_are_let_in() {
        let here: SocketAddr = "127.0.0.1:80".parse().unwrap();
        let ask = |door: &Door, host, authorization, token| {
            let caller = Caller {
                host: Some(host),
                page: false,
                authorization,
                token,
            };
            door.admits(&caller, here).err()
        };
        let local = Door {
            token: None,
            open: false,
        };
        assert_eq!(ask(&local, "127.0.0.1:80", None, None), None);
        assert_eq!(ask(&local, "evil.test", None, None), Some(403));
        let open = Door {
            token: Some("long enough to be one".into()),
            open: true,
        };
        let right = "Bearer long enough to be one";
        assert_eq!(ask(&open, "stint.test", Some(right), None), None);
        assert_eq!(
            ask(&open, "stint.test", None, Some("long enough to be one")),
            None
        );
        for wrong in ["Bearer long enough to be on", "Basic x", ""] {
            assert_eq!(ask(&open, "stint.test", Some(wrong), None), Some(401));
        }
        let page = Caller {
            host: Some("stint.test"),
            page: true,
            authorization: Some(right),
            token: None,
        };
        assert_eq!(open.admits(&page, here), Err(403));
    }
}
