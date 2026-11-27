use super::{Middleware, Next};
use crate::error::Error;
use crate::request::{ConnectInfo, Request};
use crate::response::{IntoResponse, Response};
use futures_util::future::BoxFuture;
use http::{header, HeaderValue};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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
    /// Use `X-Forwarded-For` / `X-Real-IP` for the client IP (only behind a trusted proxy).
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
            let fwd = req
                .headers()
                .get("x-forwarded-for")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.split(',').next())
                .map(|s| s.trim().to_string())
                .or_else(|| {
                    req.headers().get("x-real-ip").and_then(|v| v.to_str().ok()).map(str::to_owned)
                });
            if let Some(ip) = fwd {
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
