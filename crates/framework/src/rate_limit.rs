//! Rate limits: how often a client may do something.
//!
//! ```
//! # use chyabrung::prelude::*;
//! # async fn store() {}
//! fn routes(route: &mut Route) {
//!     route.post("/messages", store).middleware(Throttle::per_minute(60));
//! }
//! ```
//!
//! In your own code, [`attempt`] counts and says whether it is allowed:
//!
//! ```
//! # use chyabrung::prelude::*;
//! # struct User { id: i64 }
//! async fn invite(user: &User) -> Result<()> {
//!     rate_limit::attempt(&format!("invitations:{}", user.id), Limit::per_minute(5)).await??;
//!     Ok(())
//! }
//! ```
//!
//! Counts are kept in the cache (`CACHE_STORE`). With several servers, use a
//! store they share, such as `redis` or `database`.

pub use chyabrung_core::rate_limit::{Limit, Quota, RateLimitStore, TooManyAttempts};

use chyabrung_core::middleware::{Middleware, Next};
use chyabrung_core::rate_limit as counting;
use chyabrung_core::{Error, IntoResponse, Request, Response, Result};
use futures_util::future::BoxFuture;
use http::HeaderValue;
use std::sync::Arc;
use std::time::Duration;

use crate::futures_util;

fn default_store() -> Result<Arc<dyn RateLimitStore>> {
    #[cfg(feature = "db")]
    return Ok(Arc::new(chyabrung_db::CacheStore::current()?));
    #[cfg(not(feature = "db"))]
    Ok(counting::MemoryRateLimits::shared())
}

fn own_key(key: &str) -> String {
    chyabrung_core::tenant::key(&format!("chy:limit:{key}"))
}

/// Count an attempt and say whether it is within the limit. The outer
/// `Result` is about the cache, the inner one about the limit, so `??` turns
/// an attempt too many into a `429` response.
pub async fn attempt(key: &str, limit: Limit) -> Result<Result<Quota, TooManyAttempts>> {
    counting::attempt(&*default_store()?, &own_key(key), limit).await
}

/// Whether an attempt would be allowed, without counting it. Count those
/// that matter with [`hit`], such as wrong passwords only.
pub async fn check(key: &str, limit: Limit) -> Result<Result<Quota, TooManyAttempts>> {
    counting::check(&*default_store()?, &own_key(key), limit).await
}

/// Count an attempt, whether or not it is within the limit.
pub async fn hit(key: &str, limit: Limit) -> Result<()> {
    counting::hit(&*default_store()?, &own_key(key), limit).await
}

/// Forget the attempts of `key`, for example after the right password.
pub async fn clear(key: &str) -> Result<()> {
    default_store()?.remove(&own_key(key)).await
}

#[derive(Clone)]
enum Who {
    Client,
    Everyone,
    Key(String),
}

/// Middleware that limits how often each client may use a route:
/// `Throttle::per_minute(60)`.
///
/// A logged-in user is counted by their id, everybody else by their address.
/// Answers have `X-RateLimit-Limit` and `X-RateLimit-Remaining`; a request
/// too many gets a `429` with `Retry-After` and never reaches the handler.
#[derive(Clone)]
pub struct Throttle {
    limits: Vec<Limit>,
    bucket: Option<String>,
    who: Who,
    trust_proxy: Option<bool>,
    store: Option<Arc<dyn RateLimitStore>>,
}

impl std::fmt::Debug for Throttle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Throttle").field("limits", &self.limits).field("bucket", &self.bucket).finish_non_exhaustive()
    }
}

impl From<Limit> for Throttle {
    fn from(limit: Limit) -> Self {
        Self::new(limit)
    }
}

impl Throttle {
    /// A throttle for a [`Limit`].
    pub fn new(limit: Limit) -> Self {
        Self { limits: vec![limit], bucket: None, who: Who::Client, trust_proxy: None, store: None }
    }
    /// `max` requests in a span of your own: `Throttle::per(100, 5.minutes())`.
    pub fn per(max: u64, span: Duration) -> Self {
        Self::new(Limit::per(max, span))
    }
    /// `max` requests per second.
    pub fn per_second(max: u64) -> Self {
        Self::new(Limit::per_second(max))
    }
    /// `max` requests per minute.
    pub fn per_minute(max: u64) -> Self {
        Self::new(Limit::per_minute(max))
    }
    /// `max` requests per hour.
    pub fn per_hour(max: u64) -> Self {
        Self::new(Limit::per_hour(max))
    }
    /// `max` requests per day.
    pub fn per_day(max: u64) -> Self {
        Self::new(Limit::per_day(max))
    }

    /// Another limit that must allow the request too:
    /// `Throttle::per_minute(10).and(Limit::per_day(100))`.
    pub fn and(mut self, limit: Limit) -> Self {
        self.limits.push(limit);
        self
    }

    /// Count under a name of its own. Without one, routes with the same limit
    /// share their count.
    pub fn bucket(mut self, name: impl Into<String>) -> Self {
        self.bucket = Some(name.into());
        self
    }

    /// One count for all clients together. Give it a [`bucket`](Self::bucket) too.
    pub fn global(mut self) -> Self {
        self.who = Who::Everyone;
        self
    }

    /// Count by this key instead of the user or address:
    /// `.by(format!("team:{}", team.id))`.
    pub fn by(mut self, key: impl Into<String>) -> Self {
        self.who = Who::Key(key.into());
        self
    }

    /// Whether to read the address from the headers of a reverse proxy.
    /// Without this, the `TRUST_PROXY` setting decides, which `chy deploy`
    /// sets. Only turn it on behind a proxy that sets `X-Real-IP` or adds to
    /// `X-Forwarded-For`: otherwise clients can choose their own address.
    pub fn trust_proxy(mut self, on: bool) -> Self {
        self.trust_proxy = Some(on);
        self
    }

    /// Keep the counts in another cache store than the default:
    /// `.store(Cache::store("redis")?)`.
    pub fn store(mut self, store: impl RateLimitStore) -> Self {
        self.store = Some(Arc::new(store));
        self
    }

    /// Check the limits, then run the rest. For middleware of your own that
    /// chooses the limit for each request.
    pub async fn handle(&self, req: Request, next: Next) -> Response {
        Middleware::handle(self, req, next).await
    }

    fn client(&self, req: &Request) -> String {
        match &self.who {
            Who::Everyone => "all".into(),
            Who::Key(key) => format!("by:{key}"),
            Who::Client => match user_id(req) {
                Some(id) => format!("user:{id}"),
                None => format!("ip:{}", counting::visitor_key(req, self.trust_proxy)),
            },
        }
    }

    fn key(&self, limit: &Limit, client: &str) -> String {
        let span = limit.span().as_millis();
        // The visitors of one tenant do not use up the limit of another.
        chyabrung_core::tenant::key(&match &self.bucket {
            Some(name) => format!("chy:throttle:{name}:{span}:{client}"),
            None => format!("chy:throttle:{}/{span}:{client}", limit.max()),
        })
    }

    async fn count(&self, client: &str) -> Result<Result<Quota, TooManyAttempts>> {
        let store = match &self.store {
            Some(store) => store.clone(),
            None => default_store()?,
        };
        // An attempt that one limit refuses does not use up the others.
        if self.limits.len() > 1 {
            for limit in &self.limits {
                if let Err(limited) = counting::check(&*store, &self.key(limit, client), *limit).await? {
                    return Ok(Err(limited));
                }
            }
        }
        let mut tightest: Option<Quota> = None;
        for limit in &self.limits {
            match counting::attempt(&*store, &self.key(limit, client), *limit).await? {
                Ok(quota) if tightest.is_none_or(|t| quota.remaining() < t.remaining()) => tightest = Some(quota),
                Ok(_) => {}
                Err(limited) => return Ok(Err(limited)),
            }
        }
        tightest.map(Ok).ok_or_else(|| Error::internal("a throttle without a limit"))
    }
}

fn user_id(req: &Request) -> Option<String> {
    #[cfg(feature = "auth")]
    {
        use chyabrung_auth::{Identity, Session};
        let known = req.extensions().get::<Identity>().map(|i| i.id.clone());
        known.or_else(|| Some(req.extensions().get::<Session>()?.identity()?.id))
    }
    #[cfg(not(feature = "auth"))]
    {
        let _ = req;
        None
    }
}

impl Middleware for Throttle {
    fn handle(&self, req: Request, next: Next) -> BoxFuture<'static, Response> {
        let throttle = self.clone();
        Box::pin(async move {
            let client = throttle.client(&req);
            let (mut res, limit, remaining) = match throttle.count(&client).await {
                Ok(Ok(quota)) => (next(req).await, quota.limit(), quota.remaining()),
                Ok(Err(limited)) => (Error::from(limited).into_response(), limited.limit(), 0),
                Err(e) => {
                    tracing::error!("the rate limit could not be counted, letting the request through: {}", e.message());
                    return next(req).await;
                }
            };
            // The innermost throttle is the most specific one.
            let headers = res.headers_mut();
            for (name, value) in [("x-ratelimit-limit", limit.max()), ("x-ratelimit-remaining", remaining)] {
                headers.entry(name).or_insert(HeaderValue::from(value));
            }
            res
        })
    }
}
