//! The address of a visitor, also behind a reverse proxy.

use crate::request::{Request, RequestExt};
use std::net::{IpAddr, SocketAddr};
use std::sync::OnceLock;

/// Which header of the reverse proxy names the visitor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TrustedProxy {
    /// There is no proxy: use the connection's address.
    None,
    /// `X-Real-IP`, or else `X-Forwarded-For`.
    Any,
    RealIp,
    ForwardedFor,
}

impl TrustedProxy {
    /// The `TRUST_PROXY` setting. `chy deploy` sets it to the header its own
    /// proxy always overwrites.
    pub(crate) fn from_env() -> Self {
        static SETTING: OnceLock<TrustedProxy> = OnceLock::new();
        *SETTING.get_or_init(|| {
            crate::config::load_dotenv();
            Self::parse(crate::config::env_value("TRUST_PROXY").as_deref())
        })
    }

    fn parse(value: Option<&str>) -> Self {
        match value.map(str::to_ascii_lowercase).as_deref() {
            None | Some("false" | "0" | "no" | "off") => Self::None,
            Some("true" | "1" | "yes" | "on") => Self::Any,
            Some("x-real-ip") => Self::RealIp,
            Some("x-forwarded-for") => Self::ForwardedFor,
            Some(other) => {
                tracing::warn!("TRUST_PROXY is `{other}`; use `x-real-ip`, `x-forwarded-for`, `true` or `false`. No proxy is trusted");
                Self::None
            }
        }
    }
}

/// The client IP as reported by a trusted reverse proxy.
pub(crate) fn proxy_client_ip(headers: &http::HeaderMap, proxy: TrustedProxy) -> Option<String> {
    if proxy == TrustedProxy::None {
        return None;
    }
    let real = headers.get("x-real-ip").and_then(|v| v.to_str().ok()).map(str::trim).filter(|v| !v.is_empty());
    if proxy != TrustedProxy::ForwardedFor {
        if let Some(ip) = real {
            return Some(ip.to_string());
        }
        if proxy == TrustedProxy::RealIp {
            return None;
        }
    }
    headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .rfind(|v| !v.is_empty())
        .map(str::to_owned)
}

/// The bucket for a client address. IPv6 users usually get a whole /64
/// network, so addresses are counted per /64: otherwise one client could
/// switch addresses on every request. IPv4-mapped IPv6 counts as IPv4.
fn client_key(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => v4.to_string(),
            None => {
                let s = v6.segments();
                format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
            }
        },
    }
}

/// The address in a proxy header. Some proxies add the port, which is another
/// one for each connection.
pub(crate) fn parse_ip(text: &str) -> Option<IpAddr> {
    let bare = text.trim_start_matches('[').trim_end_matches(']');
    bare.parse().ok().or_else(|| text.parse::<SocketAddr>().ok().map(|a| a.ip()))
}

/// The address of the visitor, by the `TRUST_PROXY` setting.
#[doc(hidden)]
pub fn visitor_ip(req: &Request) -> Option<IpAddr> {
    let ip = match proxy_client_ip(req.headers(), TrustedProxy::from_env()) {
        Some(ip) => parse_ip(&ip),
        None => req.client_ip(),
    };
    ip.map(|ip| ip.to_canonical())
}

/// What a visitor without a login is counted by. `trust_proxy` overrides the
/// `TRUST_PROXY` setting.
pub(crate) fn visitor_key(req: &Request, trust_proxy: Option<bool>) -> String {
    let proxy = match trust_proxy {
        Some(true) => TrustedProxy::Any,
        Some(false) => TrustedProxy::None,
        None => TrustedProxy::from_env(),
    };
    match proxy_client_ip(req.headers(), proxy) {
        Some(ip) => parse_ip(&ip).map(client_key).unwrap_or(ip),
        None => req.client_ip().map_or_else(|| "unknown".into(), client_key),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use http::HeaderValue;

    fn headers(pairs: &[(&str, &str)]) -> http::HeaderMap {
        let mut h = http::HeaderMap::new();
        for (k, v) in pairs {
            h.append(http::HeaderName::from_bytes(k.as_bytes()).unwrap(), HeaderValue::from_str(v).unwrap());
        }
        h
    }

    #[test]
    fn proxy_ip_ignores_client_supplied_forwarded_entries() {
        // Nginx appends the real address; the spoofed first entry must be ignored.
        let h = headers(&[("x-forwarded-for", "6.6.6.6, 203.0.113.9")]);
        assert_eq!(proxy_client_ip(&h, TrustedProxy::Any).as_deref(), Some("203.0.113.9"));
        let h = headers(&[("x-forwarded-for", "6.6.6.6"), ("x-forwarded-for", "203.0.113.9")]);
        assert_eq!(proxy_client_ip(&h, TrustedProxy::Any).as_deref(), Some("203.0.113.9"));
        let h = headers(&[("x-forwarded-for", "6.6.6.6, 1.1.1.1"), ("x-real-ip", "203.0.113.9")]);
        assert_eq!(proxy_client_ip(&h, TrustedProxy::Any).as_deref(), Some("203.0.113.9"));
        assert_eq!(proxy_client_ip(&headers(&[]), TrustedProxy::Any), None);
    }

    #[test]
    fn only_the_chosen_proxy_header_counts() {
        let h = headers(&[("x-forwarded-for", "6.6.6.6, 203.0.113.9"), ("x-real-ip", "7.7.7.7")]);
        for (setting, ip) in [
            (None, None),
            (Some("false"), None),
            (Some("nonsense"), None),
            (Some("x-forwarded-for"), Some("203.0.113.9")),
            (Some("X-Real-IP"), Some("7.7.7.7")),
            (Some("true"), Some("7.7.7.7")),
        ] {
            assert_eq!(proxy_client_ip(&h, TrustedProxy::parse(setting)).as_deref(), ip, "{setting:?}");
        }
        let faked = headers(&[("x-forwarded-for", "6.6.6.6")]);
        assert_eq!(proxy_client_ip(&faked, TrustedProxy::RealIp), None);
    }

    #[test]
    fn the_port_of_a_visitor_does_not_count() {
        let key = |from: &str| {
            let req = http::Request::builder().header("x-forwarded-for", from).body(crate::Body::empty()).unwrap();
            visitor_key(&req, Some(true))
        };
        assert_eq!(key("203.0.113.9:5678"), "203.0.113.9");
        assert_eq!(key("203.0.113.9"), "203.0.113.9");
        assert_eq!(key("[2001:db8:1:2::1]:5678"), "2001:db8:1:2::/64");
        assert_eq!(key("[2001:db8:1:2::1]"), "2001:db8:1:2::/64");
        assert_eq!(key("unknown"), "unknown");
    }

    #[test]
    fn ipv6_is_counted_per_64() {
        let a: IpAddr = "2001:db8:1:2:aaaa::1".parse().unwrap();
        let b: IpAddr = "2001:db8:1:2:ffff::9".parse().unwrap();
        let c: IpAddr = "2001:db8:1:3::1".parse().unwrap();
        assert_eq!(client_key(a), client_key(b));
        assert_ne!(client_key(a), client_key(c));
        assert_eq!(client_key("::ffff:203.0.113.9".parse().unwrap()), "203.0.113.9");
        assert_eq!(client_key("203.0.113.9".parse().unwrap()), "203.0.113.9");
    }
}
