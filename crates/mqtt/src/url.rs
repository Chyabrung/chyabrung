//! Addresses such as `mqtts://ann:secret@broker.example.com`.

use chyabrung_core::{Error, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Address {
    pub encrypted: bool,
    /// Over a WebSocket, with this path.
    pub web: Option<String>,
    pub host: String,
    pub port: u16,
}

impl Address {
    fn read(text: &str, like: &Shape) -> Option<Self> {
        let (host, port) = host_and_port(text)?;
        Some(Self { encrypted: like.encrypted, web: like.web.clone(), host, port: port.unwrap_or(like.port) })
    }

    /// Where a server sends its clients: `host`, `host:port`, or an address
    /// with `://`. Encryption can't be dropped on the way.
    pub(crate) fn redirected(&self, to: &str) -> Option<Self> {
        let to = to.split([' ', ',']).find(|t| !t.is_empty())?;
        let shape = match to.split_once("://") {
            Some((scheme, _)) => Shape::of(scheme).filter(|s| s.encrypted || !self.encrypted)?,
            None => Shape { encrypted: self.encrypted, web: self.web.clone(), port: self.port },
        };
        let to = to.split_once("://").map_or(to, |(_, rest)| rest);
        Self::read(to.split('/').next().unwrap_or_default(), &shape)
    }
}

impl std::fmt::Display for Address {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.host.contains(':') {
            true => write!(f, "[{}]:{}", self.host, self.port),
            false => write!(f, "{}:{}", self.host, self.port),
        }
    }
}

struct Shape {
    encrypted: bool,
    web: Option<String>,
    port: u16,
}

impl Shape {
    fn of(scheme: &str) -> Option<Self> {
        let (encrypted, web, port) = match scheme.to_ascii_lowercase().as_str() {
            "mqtt" | "tcp" => (false, false, 1883),
            "mqtts" | "ssl" | "tls" => (true, false, 8883),
            "ws" => (false, true, 80),
            "wss" => (true, true, 443),
            _ => return None,
        };
        Some(Self { encrypted, web: web.then(|| "/mqtt".to_string()), port })
    }
}

fn host_and_port(text: &str) -> Option<(String, Option<u16>)> {
    let (host, port) = match text.rsplit_once(':') {
        Some((host, port)) if !port.contains(']') => (host, Some(port.parse().ok()?)),
        _ => (text, None),
    };
    let host = host.trim_matches(['[', ']']);
    (!host.is_empty()).then(|| (host.to_string(), port))
}

/// Servers to try one after another, and who logs in there.
pub(crate) struct Url {
    pub addresses: Vec<Address>,
    pub login: Option<(String, String)>,
}

fn decode(text: &str) -> String {
    percent_encoding::percent_decode_str(text).decode_utf8_lossy().into_owned()
}

impl Url {
    pub(crate) fn parse(url: &str) -> Result<Self> {
        const LIKE: &str = "write it like mqtt://127.0.0.1:1883, mqtts://broker.example.com or wss://broker.example.com/mqtt";
        let Some((scheme, rest)) = url.split_once("://") else {
            return Err(Error::internal(format!("the MQTT address is not complete: {LIKE}")));
        };
        let Some(mut shape) = Shape::of(scheme) else {
            return Err(Error::internal(format!("`{scheme}://` is not an address of an MQTT server: {LIKE}")));
        };
        let (rest, query) = rest.split_once('?').map_or((rest, None), |(r, q)| (r, Some(q)));
        let (hosts, path) = rest.split_once('/').map_or((rest, None), |(h, p)| (h, Some(p)));
        if let (Some(web), Some(path)) = (&mut shape.web, path) {
            *web = format!("/{path}{}", query.map(|q| format!("?{q}")).unwrap_or_default());
        }
        let (login, hosts) = hosts.rsplit_once('@').map_or((None, hosts), |(l, h)| (Some(l), h));
        let login = login.map(|l| l.split_once(':').unwrap_or((l, ""))).map(|(u, p)| (decode(u), decode(p)));
        let addresses: Option<Vec<Address>> = hosts.split(',').map(|host| Address::read(host.trim(), &shape)).collect();
        match addresses {
            Some(addresses) => Ok(Self { addresses, login }),
            None => Err(Error::internal(format!("the MQTT address needs a host and a port that is a number: {LIKE}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(url: &str) -> Vec<String> {
        Url::parse(url).unwrap().addresses.iter().map(|a| a.to_string()).collect()
    }

    #[test]
    fn reads_addresses() {
        let url = Url::parse("mqtts://ann:s%40c:rt@a.example.com,b.example.com:99").unwrap();
        assert_eq!(url.login, Some(("ann".into(), "s@c:rt".into())));
        assert!(url.addresses.iter().all(|a| a.encrypted));
        assert_eq!(all("mqtts://ann@a.example.com,b.example.com:99"), ["a.example.com:8883", "b.example.com:99"]);
        assert_eq!(all("mqtt://[::1]"), ["[::1]:1883"]);
        assert_eq!(all("mqtt://[::1]:5/"), ["[::1]:5"]);
        assert_eq!(Url::parse("wss://h/a/b?c=d").unwrap().addresses[0].web.as_deref(), Some("/a/b?c=d"));
        assert_eq!(Url::parse("ws://h").unwrap().addresses[0].web.as_deref(), Some("/mqtt"));
        for bad in ["localhost", "http://x", "mqtt://", "mqtt://a:secret@h:port", "mqtt://a,,b", "mqtt://h:99999"] {
            let why = Url::parse(bad).err().unwrap_or_else(|| panic!("{bad}")).message().to_string();
            assert!(why.contains("mqtt://127.0.0.1") && !why.contains("secret"), "{why}");
        }
    }

    #[test]
    fn follows_servers_that_moved() {
        let from = Url::parse("mqtts://a").unwrap().addresses.remove(0);
        assert_eq!(from.redirected("b:7 c").unwrap().to_string(), "b:7");
        assert!(from.redirected("b").unwrap().encrypted);
        assert!(from.redirected("mqtt://b").is_none(), "encryption is not dropped");
        assert!(from.redirected("").is_none());
    }
}
