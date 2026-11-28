use super::{Middleware, Next};
use crate::error::Error;
use crate::request::{ConnectInfo, Request};
use crate::response::{IntoResponse, Response};
use futures_util::future::BoxFuture;
use http::{header, HeaderValue};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Upper bound on tracked clients, so spoofed or rotating keys cannot exhaust memory.
const MAX_TRACKED_CLIENTS: usize = 100_000;

/// The client IP as reported by a trusted reverse proxy.
fn proxy_client_ip(headers: &http::HeaderMap) -> Option<String> {
    let real = headers.get("x-real-ip").and_then(|v| v.to_str().ok()).map(str::trim).filter(|v| !v.is_empty());
    if let Some(ip) = real {
        return Some(ip.to_string());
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

type KeyFn = Arc<dyn Fn(&Request) -> String + Send + Sync>;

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
/// `Retry-After` headers. For multi-instance deployments use a shared store
/// (e.g. the Redis cache) in a custom middleware.
#[derive(Clone)]
pub struct RateLimit {
    max: u64,
    window: Duration,
    trust_proxy: bool,
    key: Option<KeyFn>,
    buckets: Arc<Mutex<Buckets>>,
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
        trust_proxy: false,
        key: None,
        buckets: Arc::new(Mutex::new(Buckets::default())),
    }
}

impl RateLimit {
    /// Read the client IP set by a trusted reverse proxy (only enable behind one).
    ///
    /// Uses `X-Real-IP` when present (Nginx sets it to the connecting address),
    /// otherwise the **last** `X-Forwarded-For` entry, the one appended by your
    /// proxy. Earlier entries are supplied by the client and never trusted.
    ///
    /// Your proxy must **set** `X-Real-IP` (Nginx: `proxy_set_header X-Real-IP
    /// $remote_addr;`) or strip it from incoming requests. A proxy that only
    /// appends `X-Forwarded-For` would let clients choose their own key by
    /// sending a fake `X-Real-IP`.
    pub fn trust_proxy(mut self, on: bool) -> Self {
        self.trust_proxy = on;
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
        if self.trust_proxy {
            if let Some(ip) = proxy_client_ip(req.headers()) {
                return ip;
            }
        }
        req.extensions()
            .get::<ConnectInfo>()
            .map(|c| c.0.ip().to_string())
            .unwrap_or_else(|| "unknown".into())
    }

    /// Record a hit; returns (allowed, remaining, reset_in).
    fn hit(&self, key: String) -> (bool, u64, Duration) {
        let now = Instant::now();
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
                // Under a flood of distinct keys, start a fresh window rather than grow without bound.
                tracing::warn!("rate limiter is tracking {} clients; resetting", b.map.len());
                b.map.clear();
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
        let (allowed, remaining, reset) = self.hit(self.key_for(&req));
        let max = self.max;
        Box::pin(async move {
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
        assert_eq!(proxy_client_ip(&h).as_deref(), Some("203.0.113.9"));
        let h = headers(&[("x-forwarded-for", "6.6.6.6"), ("x-forwarded-for", "203.0.113.9")]);
        assert_eq!(proxy_client_ip(&h).as_deref(), Some("203.0.113.9"));
        let h = headers(&[("x-forwarded-for", "6.6.6.6, 1.1.1.1"), ("x-real-ip", "203.0.113.9")]);
        assert_eq!(proxy_client_ip(&h).as_deref(), Some("203.0.113.9"));
        assert_eq!(proxy_client_ip(&headers(&[])), None);
    }

    #[test]
    fn tracked_clients_are_bounded() {
        let rl = rate_limit(5, Duration::from_secs(60));
        for i in 0..(MAX_TRACKED_CLIENTS + 10) {
            rl.hit(format!("k{i}"));
        }
        assert!(rl.buckets.lock().unwrap().map.len() <= MAX_TRACKED_CLIENTS);
    }
}
