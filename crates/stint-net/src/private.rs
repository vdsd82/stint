//! Telling the public internet from this machine and the networks around it,
//! for a browser that strangers may give addresses to.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use url::{Host, Url};
use wreq::dns::{Addrs, Name, Resolve, Resolving};

/// Whether an address is one that only this machine or a network of its own
/// can mean, or that no machine has.
pub fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => private_v4(ip),
        IpAddr::V6(ip) => private_v6(ip),
    }
}

fn private_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    match a {
        0 | 10 | 127 | 224.. => true,
        100 => b & 0xc0 == 64,
        169 => b == 254,
        172 => b & 0xf0 == 16,
        192 => b == 168 || b == 0 && matches!(c, 0 | 2) || b == 88 && c == 99,
        198 => b & 0xfe == 18 || b == 51 && c == 100,
        203 => b == 0 && c == 113,
        _ => false,
    }
}

fn private_v6(ip: Ipv6Addr) -> bool {
    let part = ip.segments();
    let v4 = |high: u16, low: u16| {
        let ([a, b], [c, d]) = (high.to_be_bytes(), low.to_be_bytes());
        private_v4(Ipv4Addr::new(a, b, c, d))
    };
    match part {
        // IPv4 by another name: mapped, compatible, translated and 6to4.
        [0, 0, 0, 0, 0, 0 | 0xffff, high, low] => v4(high, low),
        [0x64, 0xff9b, 0, 0, 0, 0, high, low] => v4(high, low),
        [0x64, 0xff9b, ..] => true,
        [0x2002, high, low, ..] => v4(high, low),
        // Teredo, documentation, and what is not for one machine far away.
        [0x2001, 0 | 0xdb8, ..] | [0x3fff, ..] => true,
        // Only this block is given out for the internet.
        _ => part[0] & 0xe000 != 0x2000,
    }
}

/// Whether the address itself says it is not of the internet. A name may
/// still turn out to be: [`PublicOnly`] sees to those.
pub fn names_private(url: &Url) -> bool {
    match url.host() {
        Some(Host::Ipv4(ip)) => private_v4(ip),
        Some(Host::Ipv6(ip)) => private_v6(ip),
        Some(Host::Domain(name)) => {
            let name = name.trim_end_matches('.').to_ascii_lowercase();
            ["localhost", "local", "internal", "home.arpa"]
                .iter()
                .any(|end| name == *end || name.ends_with(&format!(".{end}")))
        }
        None => false,
    }
}

/// Finds the addresses of names, and leaves out the private ones. What is
/// connected to is what was looked at, so a name that changes its mind
/// between the two gains nothing.
pub(crate) struct PublicOnly {
    /// The host of a proxy the caller chose, wherever it is.
    pub proxy: Option<String>,
}

impl Resolve for PublicOnly {
    fn resolve(&self, name: Name) -> Resolving {
        let chosen = self.proxy.as_deref() == Some(name.as_str());
        Box::pin(async move {
            let found = tokio::net::lookup_host((name.as_str(), 0)).await?;
            let found: Vec<SocketAddr> = found
                .filter(|address| chosen || !is_private(address.ip()))
                .collect();
            if found.is_empty() {
                return Err(format!("{name} is not on the public internet").into());
            }
            Ok(Box::new(found.into_iter()) as Addrs)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_of_this_machine_and_its_networks_are_private() {
        for ip in [
            "127.0.0.1",
            "0.0.0.0",
            "10.1.2.3",
            "172.31.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "255.255.255.255",
            "::1",
            "::",
            "::ffff:127.0.0.1",
            "64:ff9b::a00:1",
            "2002:7f00:1::",
            "fd00::1",
            "fe80::1",
            "ff02::1",
        ] {
            assert!(is_private(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "1.1.1.1",
            "172.32.0.1",
            "100.128.0.1",
            "93.184.216.34",
            "2606:4700::1111",
            "::ffff:1.1.1.1",
            "64:ff9b::101:101",
        ] {
            assert!(!is_private(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn a_name_for_this_machine_leads_nowhere() {
        let io = tokio::runtime::Runtime::new().unwrap();
        let find = |proxy: Option<String>| {
            io.block_on(PublicOnly { proxy }.resolve(Name::from("localhost")))
        };
        assert!(find(None).is_err());
        assert!(find(Some("localhost".into())).is_ok());
    }

    #[test]
    fn an_address_is_read_as_a_browser_reads_it() {
        let private = |url: &str| names_private(&Url::parse(url).unwrap());
        for url in [
            "http://127.1/",
            "http://0x7f000001/",
            "http://2130706433/",
            "http://[::ffff:7f00:1]/",
            "http://LOCALHOST./",
            "http://a.localhost/",
            "http://metadata.google.internal/",
            "http://printer.local/",
        ] {
            assert!(private(url), "{url}");
        }
        assert!(!private("https://example.com/"));
        assert!(!private("https://localhost.example.com/"));
    }
}
