use super::{Middleware, Next};
use crate::error::Error;
use crate::request::{ConnectInfo, Request};
use crate::response::{IntoResponse, Response};
use futures_util::future::BoxFuture;
use http::{header, HeaderValue};
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Upper bound on tracked clients, so spoofed or rotating keys cannot exhaust memory.
const MAX_TRACKED_CLIENTS: usize = 100_000;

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
        crate::config::load_dotenv();
        Self::parse(crate::config::env_value("TRUST_PROXY").as_deref())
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

type KeyFn = Arc<dyn Fn(&Request) -> String + Send + Sync>;

/// Where a rate limit keeps its counts, so several servers share them.
/// The cache stores implement it: `rate_limit(60, 1.minutes()).store(Cache::store("redis")?)`.
pub trait RateLimitStore: Send + Sync + 'static {
    /// Count one hit for `key` in a window of `window`. Returns the hits in
    /// the current window and the time until it resets.
    fn hit(&self, key: String, window: Duration) -> BoxFuture<'static, crate::Result<(u64, Duration)>>;
}

/// In-memory fixed-window rate limiter keyed by client IP (or a custom key).
///
/// ```
/// # use chyabrung_core::prelude::*;
/// # use std::time::Duration;
/// // 60 requests per minute per IP
/// let app = App::new().middleware(rate_limit(60, Duration::from_secs(60)));
/// ```
///
/// Adds `X-RateLimit-Limit`, `X-RateLimit-Remaining` and, when limited,
/// `Retry-After` headers. Counts are kept in this process; when several
/// servers run the app, share them with [`RateLimit::store`].
#[derive(Clone)]
pub struct RateLimit {
    max: u64,
    window: Duration,
    proxy: TrustedProxy,
    key: Option<KeyFn>,
    buckets: Arc<Mutex<Buckets>>,
    store: Option<Arc<dyn RateLimitStore>>,
}

impl std::fmt::Debug for RateLimit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RateLimit").field("max", &self.max).field("window", &self.window).finish()
    }
}

#[derive(Default)]
struct Buckets {
    map: HashMap<String, (Instant, u64)>,
    last_sweep: Option<Instant>,
}

/// Allow `max` requests per `window` per client.
pub fn rate_limit(max: u64, window: Duration) -> RateLimit {
    RateLimit {
        max,
        window,
        proxy: TrustedProxy::from_env(),
        key: None,
        buckets: Arc::new(Mutex::new(Buckets::default())),
        store: None,
    }
}

impl RateLimit {
    /// Read the client IP set by a trusted reverse proxy (only enable behind
    /// one). Without this call the `TRUST_PROXY` setting decides, which
    /// `chy deploy` sets for you: `x-real-ip`, `x-forwarded-for`, `true` (either
    /// one) or `false`.
    ///
    /// With `true` it uses `X-Real-IP` when present (Nginx sets it to the connecting address),
    /// otherwise the **last** `X-Forwarded-For` entry, the one appended by your
    /// proxy. Earlier entries are supplied by the client and never trusted.
    ///
    /// Your proxy must **set** `X-Real-IP` (Nginx: `proxy_set_header X-Real-IP
    /// $remote_addr;`) or strip it from incoming requests. A proxy that only
    /// appends `X-Forwarded-For` would let clients choose their own key by
    /// sending a fake `X-Real-IP`.
    pub fn trust_proxy(mut self, on: bool) -> Self {
        self.proxy = if on { TrustedProxy::Any } else { TrustedProxy::None };
        self
    }
    /// Keep the counts in a shared store (a cache store such as Redis or the
    /// database), so every server running the app counts together. If the
    /// store fails, requests are let through and the error is logged.
    pub fn store(mut self, store: impl RateLimitStore) -> Self {
        self.store = Some(Arc::new(store));
        self
    }

    /// Use a custom key (e.g. API token or user id).
    pub fn key_by(mut self, f: impl Fn(&Request) -> String + Send + Sync + 'static) -> Self {
        self.key = Some(Arc::new(f));
        self
    }

    fn key_for(&self, req: &Request) -> String {
        if let Some(k) = &self.key {
            return k(req);
        }
        if let Some(ip) = proxy_client_ip(req.headers(), self.proxy) {
            return match ip.parse::<IpAddr>() {
                Ok(ip) => client_key(ip),
                Err(_) => ip,
            };
        }
        req.extensions()
            .get::<ConnectInfo>()
            .map(|c| client_key(c.0.ip()))
            .unwrap_or_else(|| "unknown".into())
    }

    /// Record a hit; returns (allowed, remaining, reset_in).
    fn hit(&self, key: String) -> (bool, u64, Duration) {
        let now = crate::clock::instant();
        let mut b = match self.buckets.lock() {
            Ok(b) => b,
            Err(p) => p.into_inner(),
        };
        let sweep = b.last_sweep.map(|t| now.duration_since(t) > self.window).unwrap_or(true);
        if sweep {
            let window = self.window;
            b.map.retain(|_, (start, _)| now.duration_since(*start) < window);
            b.last_sweep = Some(now);
        }
        if b.map.len() >= MAX_TRACKED_CLIENTS && !b.map.contains_key(&key) {
            let window = self.window;
            b.map.retain(|_, (start, _)| now.duration_since(*start) < window);
            b.last_sweep = Some(now);
            if b.map.len() >= MAX_TRACKED_CLIENTS {
                // Under a flood of distinct keys, forget the least active
                // clients. Busy ones (like someone guessing passwords) keep
                // their count, so rotating addresses cannot reset them.
                tracing::warn!("rate limiter is tracking {} clients; dropping the least active", b.map.len());
                let mut counts: Vec<u64> = b.map.values().map(|(_, n)| *n).collect();
                let cut = counts.len() / 10;
                let (_, threshold, _) = counts.select_nth_unstable(cut);
                let threshold = *threshold;
                let mut dropped = 0;
                b.map.retain(|_, (_, n)| {
                    let keep = *n > threshold || dropped > cut;
                    if !keep {
                        dropped += 1;
                    }
                    keep
                });
            }
        }
        let entry = b.map.entry(key).or_insert((now, 0));
        if now.duration_since(entry.0) >= self.window {
            *entry = (now, 0);
        }
        entry.1 += 1;
        let reset = self.window.saturating_sub(now.duration_since(entry.0));
        (entry.1 <= self.max, self.max.saturating_sub(entry.1), reset)
    }
}

impl Middleware for RateLimit {
    fn handle(&self, req: Request, next: Next) -> BoxFuture<'static, Response> {
        let key = self.key_for(&req);
        let max = self.max;
        let window = self.window;
        let shared = self.store.clone();
        let local = if shared.is_none() { Some(self.hit(key.clone())) } else { None };
        Box::pin(async move {
            let (allowed, remaining, reset) = match (local, shared) {
                (Some(hit), _) => hit,
                (None, Some(store)) => match store.hit(format!("chy:hits:{key}"), window).await {
                    Ok((hits, reset)) => (hits <= max, max.saturating_sub(hits), reset),
                    Err(e) => {
                        tracing::warn!("rate limit store failed, letting the request through: {}", e.message());
                        (true, max, window)
                    }
                },
                (None, None) => (true, max, window),
            };
            let mut res = if allowed {
                next(req).await
            } else {
                let secs = reset.as_secs().max(1).to_string();
                let mut res = Error::too_many_requests("Too many requests, slow down.").into_response();
                if let Ok(v) = HeaderValue::from_str(&secs) {
                    res.headers_mut().insert(header::RETRY_AFTER, v);
                }
                res
            };
            let h = res.headers_mut();
            h.insert("x-ratelimit-limit", HeaderValue::from(max));
            h.insert("x-ratelimit-remaining", HeaderValue::from(remaining));
            res
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn tracked_clients_are_bounded() {
        let rl = rate_limit(5, Duration::from_secs(60));
        for i in 0..(MAX_TRACKED_CLIENTS + 10) {
            rl.hit(format!("k{i}"));
        }
        assert!(rl.buckets.lock().unwrap().map.len() <= MAX_TRACKED_CLIENTS);
    }

    #[test]
    fn a_flood_of_new_clients_does_not_reset_a_busy_one() {
        let rl = rate_limit(5, Duration::from_secs(60));
        for _ in 0..5 {
            assert!(rl.hit("attacker".into()).0);
        }
        for i in 0..(MAX_TRACKED_CLIENTS + 10) {
            rl.hit(format!("k{i}"));
        }
        assert!(!rl.hit("attacker".into()).0, "the flood reset the attacker's count");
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
