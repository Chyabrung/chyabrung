//! `MESSAGES_URL`: which message server to use.

use crate::transport::Transport;
use chyabrung_core::{Error, Result};
use std::sync::Arc;

/// The parts of an address such as `mqtt://user:secret@host:1883?a=b`.
#[allow(dead_code)]
pub(crate) struct Url {
    pub(crate) scheme: String,
    pub(crate) user: Option<String>,
    pub(crate) password: Option<String>,
    /// `host`, `host:port`, or several with commas.
    pub(crate) hosts: String,
    query: Vec<(String, String)>,
}

fn decode(text: &str) -> String {
    percent_encoding::percent_decode_str(text).decode_utf8_lossy().into_owned()
}

#[allow(dead_code)]
impl Url {
    pub(crate) fn parse(url: &str) -> Option<Self> {
        let (scheme, rest) = url.split_once("://")?;
        let (rest, query) = rest.split_once('?').unwrap_or((rest, ""));
        let rest = rest.split('/').next().unwrap_or_default();
        let (login, hosts) = rest.rsplit_once('@').map_or((None, rest), |(l, h)| (Some(l), h));
        let (user, password) = match login.map(|l| l.split_once(':').unwrap_or((l, ""))) {
            Some((user, password)) => (Some(decode(user)), Some(decode(password))),
            None => (None, None),
        };
        if hosts.is_empty() {
            return None;
        }
        let query = query.split('&').filter_map(|p| p.split_once('=')).map(|(k, v)| (decode(k), decode(v))).collect();
        Some(Self { scheme: scheme.to_ascii_lowercase(), user, password, hosts: hosts.into(), query })
    }

    pub(crate) fn query(&self, key: &str) -> Option<&str> {
        self.query.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    /// The only host and its port.
    pub(crate) fn host(&self, default_port: u16) -> Option<(String, u16)> {
        let (host, port) = match self.hosts.rsplit_once(':') {
            Some((host, port)) if !port.contains(']') => (host, port.parse().ok()?),
            _ => (self.hosts.as_str(), default_port),
        };
        Some((host.trim_matches(['[', ']']).to_string(), port))
    }
}

#[allow(unused_variables)]
fn driver(url: &str, parsed: &Url, feature: &str) -> Option<Result<Arc<dyn Transport>>> {
    match feature {
        #[cfg(feature = "redis")]
        "redis" => Some(crate::redis::Redis::new(url).map(|t| Arc::new(crate::transport::Steady(Arc::new(t))) as _)),
        #[cfg(feature = "nats")]
        "nats" => Some(crate::nats::Nats::new(url).map(|t| Arc::new(crate::transport::Steady(Arc::new(t))) as _)),
        #[cfg(feature = "mqtt")]
        "mqtt" => Some(crate::mqtt::Mqtt::new(parsed).map(|t| Arc::new(t) as _)),
        #[cfg(feature = "rabbitmq")]
        "rabbitmq" => Some(crate::rabbitmq::RabbitMq::new(url).map(|t| Arc::new(crate::transport::Steady(Arc::new(t))) as _)),
        #[cfg(feature = "kafka")]
        "kafka" => Some(crate::kafka::Kafka::new(parsed).map(|t| Arc::new(crate::transport::Steady(Arc::new(t))) as _)),
        _ => None,
    }
}

/// The transport for an address. It connects when it is first used.
pub(crate) fn connect(url: &str) -> Result<Arc<dyn Transport>> {
    const KNOWN: &str = "start it with redis://, nats://, mqtt://, amqp:// or kafka://, such as redis://127.0.0.1:6379";
    let Some(parsed) = Url::parse(url) else {
        return Err(Error::internal(format!("the address of the message server (MESSAGES_URL) is not complete: {KNOWN}")));
    };
    let feature = match parsed.scheme.as_str() {
        "redis" | "rediss" => "redis",
        "nats" | "tls" => "nats",
        "mqtt" | "mqtts" => "mqtt",
        "amqp" | "amqps" => "rabbitmq",
        "kafka" | "kafka+ssl" => "kafka",
        "grpc" | "http" | "https" => {
            return Err(Error::internal(
                "gRPC needs a .proto file: use `Service::client(\"orders\").transport(Grpc::connect(\"proto/orders.proto\", url))` instead of MESSAGES_URL",
            ))
        }
        other => return Err(Error::internal(format!("messages can't travel with `{other}://`: {KNOWN}"))),
    };
    driver(url, &parsed, feature)
        .unwrap_or_else(|| Err(Error::internal(format!("messages with `{}://` need one more feature: run `chy add {feature}`", parsed.scheme))))
}

/// Encrypted connections all use the same library.
#[cfg(any(feature = "nats", feature = "mqtt", feature = "rabbitmq", feature = "kafka", feature = "grpc"))]
#[allow(deprecated)]
pub(crate) fn tls() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

/// An error of a message server, without the password in its address.
#[allow(dead_code)]
pub(crate) fn failed(what: &str, error: impl std::fmt::Display) -> Error {
    Error::unavailable(format!("{what}: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_addresses() {
        let url = Url::parse("mqtts://ann:s%40crt@broker.example.com:8883/x?mechanism=plain").unwrap();
        assert_eq!((url.scheme.as_str(), url.user.as_deref(), url.password.as_deref()), ("mqtts", Some("ann"), Some("s@crt")));
        assert_eq!(url.host(1883), Some(("broker.example.com".into(), 8883)));
        assert_eq!(url.query("mechanism"), Some("plain"));
        assert_eq!(Url::parse("mqtt://localhost").unwrap().host(1883), Some(("localhost".into(), 1883)));
        assert_eq!(Url::parse("mqtt://[::1]").unwrap().host(1883), Some(("::1".into(), 1883)));
        assert_eq!(Url::parse("mqtt://[::1]:99").unwrap().host(1883), Some(("::1".into(), 99)));
        assert_eq!(Url::parse("kafka://a:9092,b:9092").unwrap().hosts, "a:9092,b:9092");
    }

    #[test]
    fn explains_addresses_that_do_not_work() {
        let why = |url: &str| connect(url).err().map(|e| e.message().to_string()).unwrap_or_default();
        assert!(why("localhost:6379").contains("not complete"));
        assert!(why("ftp://localhost").contains("ftp://"));
        assert!(why("grpc://localhost").contains(".proto"));
        #[cfg(not(feature = "nats"))]
        assert!(why("nats://localhost").contains("chy add nats"));
        assert!(!why("ftp://ann:secret@localhost").contains("secret"));
    }
}
