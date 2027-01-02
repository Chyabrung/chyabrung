//! Idempotency: a request sent twice does its work once.
//!
//! ```
//! # use chyabrung::prelude::*;
//! # async fn store() {}
//! fn routes(route: &mut Route) {
//!     route.post("/orders", store).middleware(idempotency());
//! }
//! ```
//!
//! The client sends an `Idempotency-Key` header, a new one for each order. When
//! it repeats a request with the same key, it gets the first answer again and
//! the handler does not run.
//!
//! Answers are kept in the cache (`CACHE_STORE`). With several servers, use a
//! store they share, such as `redis` or `database`.

use crate::futures_util::future::BoxFuture;
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use chyabrung_core::duration::Lifetime;
use chyabrung_core::extract::read_limited;
use chyabrung_core::middleware::{Middleware, Next};
use chyabrung_core::reexports::hyper::body::Body as _;
use chyabrung_core::request::body_limit_of;
use chyabrung_core::{Body, Error, IntoResponse, Request, RequestExt, Response, Result};
use chyabrung_db::CacheStore;
use http::{header, HeaderName, HeaderValue, Method, StatusCode};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

const HEADER: &str = "idempotency-key";
const MAX_KEY: usize = 255;
/// A larger answer is not kept.
const MAX_ANSWER: u64 = 1024 * 1024;
/// How long a key stays taken after its server stopped in the middle.
const RUNNING: Duration = Duration::from_secs(60);
const BEAT: Duration = Duration::from_secs(20);

/// Middleware that does the work of a repeated request only once:
/// `route.post("/orders", store).middleware(idempotency())`.
///
/// It looks at `POST`, `PUT`, `PATCH` and `DELETE` requests with an
/// `Idempotency-Key` header. Add it after `authenticate()` or `sessions()`,
/// so every user has keys of their own.
pub fn idempotency() -> Idempotency {
    Idempotency { keep: Duration::from_secs(86_400), required: false, store: None }
}

/// See [`idempotency`].
#[derive(Debug, Clone)]
pub struct Idempotency {
    keep: Duration,
    required: bool,
    store: Option<CacheStore>,
}

impl Idempotency {
    /// How long an answer is kept (default: 24 hours):
    /// `.keep_for(7.days())`.
    pub fn keep_for(mut self, time: Duration) -> Self {
        self.keep = time.max(Duration::from_secs(1));
        self
    }

    /// Refuse requests without a key with a `400`.
    pub fn required(mut self) -> Self {
        self.required = true;
        self
    }

    /// Keep the answers in another cache store than the default:
    /// `.store(Cache::store("redis")?)`.
    pub fn store(mut self, store: CacheStore) -> Self {
        self.store = Some(store);
        self
    }

    async fn answer(&self, req: Request, next: Next) -> Result<Response> {
        if !matches!(*req.method(), Method::POST | Method::PUT | Method::PATCH | Method::DELETE) {
            return Ok(next(req).await);
        }
        let Some(key) = req.headers().get(HEADER) else {
            if self.required {
                return Err(Error::bad_request("Send an `Idempotency-Key` header with a new random value for each action")
                    .with_code("idempotency_key_missing"));
            }
            return Ok(next(req).await);
        };
        let valid = |k: &&str| !k.is_empty() && k.len() <= MAX_KEY;
        let Some(key) = key.to_str().ok().map(str::trim).filter(valid) else {
            return Err(Error::bad_request(format!("`Idempotency-Key` must be 1 to {MAX_KEY} plain characters"))
                .with_code("idempotency_key_invalid"));
        };
        let slot = format!("chy:idempotency:{}", hash([owner(&req).as_bytes(), key.as_bytes()]));

        let (parts, body) = req.into_parts();
        let body = read_limited(body, body_limit_of(&parts.extensions)).await?;
        let content_type = parts.headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("");
        let request = fingerprint(&parts.method, &parts.uri.to_string(), content_type, &body);
        let req = Request::from_parts(parts, Body::from(body));

        let store = match &self.store {
            Some(store) => store.clone(),
            None => CacheStore::current()?,
        };
        let entry = Entry { request, state: State::Running };
        for _ in 0..5 {
            if store.add(&slot, &entry, RUNNING).await.map_err(cache_down)? {
                return Ok(Unstoppable(Some(Box::pin(run(store, slot, entry, self.keep, req, next)))).await);
            }
            // Missing: the first request failed just now, so this one may try.
            if let Some(first) = store.get::<Entry>(&slot).await.map_err(cache_down)? {
                return first.repeat(&entry.request);
            }
        }
        Err(in_progress())
    }
}

impl Middleware for Idempotency {
    fn handle(&self, req: Request, next: Next) -> BoxFuture<'static, Response> {
        let this = self.clone();
        Box::pin(async move { this.answer(req, next).await.unwrap_or_else(IntoResponse::into_response) })
    }
}

/// What the cache holds for a key.
#[derive(Serialize, Deserialize)]
struct Entry {
    /// Tells whether a repeat is the same request.
    request: String,
    state: State,
}

#[derive(Serialize, Deserialize)]
enum State {
    Running,
    Done(Answer),
    /// Done, with an answer that could not be kept.
    TooLarge,
}

#[derive(Serialize, Deserialize)]
struct Answer {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
    /// The body is not text, so `body` is base64.
    binary: bool,
}

impl Entry {
    fn repeat(self, request: &str) -> Result<Response> {
        if self.request != request {
            return Err(Error::unprocessable("This `Idempotency-Key` was already used for a different request. Use a new key")
                .with_code("idempotency_key_reused"));
        }
        match self.state {
            State::Running => Err(in_progress()),
            State::Done(answer) => answer.into_response(),
            State::TooLarge => {
                Err(Error::conflict("This request was already done, but its answer was too large to keep")
                    .with_code("idempotency_answer_not_kept"))
            }
        }
    }
}

impl Answer {
    fn new(parts: &http::response::Parts, body: &[u8]) -> Self {
        let headers = parts
            .headers
            .iter()
            .filter(|(name, _)| *name != header::SET_COOKIE)
            .filter_map(|(name, value)| Some((name.to_string(), value.to_str().ok()?.to_string())))
            .collect();
        let (body, binary) = match std::str::from_utf8(body) {
            Ok(text) => (text.to_string(), false),
            Err(_) => (BASE64.encode(body), true),
        };
        Self { status: parts.status.as_u16(), headers, body, binary }
    }

    fn into_response(self) -> Result<Response> {
        let body = if self.binary { BASE64.decode(&self.body).map_err(Error::from_err)? } else { self.body.into_bytes() };
        let mut res = Response::new(Body::from(body));
        *res.status_mut() = StatusCode::from_u16(self.status).map_err(Error::from_err)?;
        for (name, value) in self.headers {
            if let (Ok(name), Ok(value)) = (HeaderName::from_bytes(name.as_bytes()), HeaderValue::from_str(&value)) {
                res.headers_mut().append(name, value);
            }
        }
        res.headers_mut().insert("idempotent-replayed", HeaderValue::from_static("true"));
        Ok(res)
    }
}

fn in_progress() -> Error {
    Error::conflict("The first request with this `Idempotency-Key` is still running. Try again shortly")
        .with_code("idempotency_in_progress")
        .with_header(header::RETRY_AFTER, HeaderValue::from_static("1"))
}

/// Without the cache nobody knows whether this is a repeat, so it must not run.
fn cache_down(e: Error) -> Error {
    tracing::error!("the idempotency key could not be checked, refusing the request: {}", e.message());
    Error::unavailable("This request can't be handled safely right now. Try again shortly")
}

/// Do the work, and keep its answer if it succeeded.
async fn run(store: CacheStore, slot: String, mut entry: Entry, keep: Duration, req: Request, next: Next) -> Response {
    let mut work = next(req);
    let res = loop {
        tokio::select! {
            res = &mut work => break res,
            _ = tokio::time::sleep(BEAT) => {
                let _ = tokio::time::timeout(Duration::from_secs(5), store.touch(&slot, RUNNING)).await;
            }
        }
    };
    if res.status().as_u16() >= 400 {
        if let Err(e) = store.forget(&slot).await {
            tracing::warn!("an idempotency key could not be freed: {}", e.message());
        }
        return res;
    }
    let small = res.body().size_hint().upper().is_some_and(|size| size <= MAX_ANSWER);
    let (res, state) = if small {
        let (parts, body) = res.into_parts();
        match body.to_bytes().await {
            Ok(body) => {
                let answer = Answer::new(&parts, &body);
                (Response::from_parts(parts, Body::from(body)), State::Done(answer))
            }
            Err(e) => (Error::from_err(e).into_response(), State::TooLarge),
        }
    } else {
        (res, State::TooLarge)
    };
    entry.state = state;
    if let Err(e) = store.put(&slot, &entry, keep.time_left()).await {
        tracing::error!("the answer for an idempotency key could not be kept, so a repeat may run again: {}", e.message());
    }
    res
}

/// Work that goes on in the background when the client hangs up: otherwise it
/// would stop halfway, and the repeat would start it again.
struct Unstoppable(Option<BoxFuture<'static, Response>>);

impl Future for Unstoppable {
    type Output = Response;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Response> {
        // Taken out while it runs, so work that panicked is not continued.
        let Some(mut work) = self.0.take() else {
            return Poll::Ready(Error::internal("this request was already answered").into_response());
        };
        let polled = work.as_mut().poll(cx);
        if polled.is_pending() {
            self.0 = Some(work);
        }
        polled
    }
}

impl Drop for Unstoppable {
    fn drop(&mut self) {
        if let (Some(work), Ok(_)) = (self.0.take(), tokio::runtime::Handle::try_current()) {
            chyabrung_db::task::spawn(work);
        }
    }
}

/// Whose key it is: nobody may get an answer meant for somebody else.
fn owner(req: &Request) -> String {
    #[allow(unused_mut)]
    let mut owner = String::new();
    #[cfg(feature = "tenancy")]
    if let Some(tenant) = req.extensions().get::<crate::tenancy::Tenant>() {
        owner = format!("tenant:{:?} ", tenant.id);
    }
    #[cfg(feature = "auth")]
    {
        use chyabrung_auth::{Identity, Session};
        let user = req.extensions().get::<Identity>().cloned();
        if let Some(user) = user.or_else(|| req.extensions().get::<Session>()?.identity()) {
            let token = user.token.map(|t| t.id);
            return format!("{owner}user:{:?} {:?} {token:?}", user.id, user.tenant);
        }
    }
    match req.header("authorization") {
        Some(login) => format!("{owner}login:{login}"),
        None => format!("{owner}ip:{}", chyabrung_core::rate_limit::visitor_key(req, None)),
    }
}

fn hash<'a>(parts: impl IntoIterator<Item = &'a [u8]>) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part);
    }
    hex::encode(hash.finalize())
}

fn fingerprint(method: &Method, uri: &str, content_type: &str, body: &[u8]) -> String {
    let kind = content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    let head = [method.as_str().as_bytes(), uri.as_bytes(), kind.as_bytes()];
    // Browsers choose a new boundary each time they send the same form.
    let boundary = content_type
        .split(';')
        .filter_map(|p| p.trim().split_once('='))
        .find(|(name, _)| name.eq_ignore_ascii_case("boundary"))
        .map(|(_, value)| value.trim_matches('"'))
        // RFC 2046 allows 70 characters. A longer one would take long to look for.
        .filter(|b| kind.starts_with("multipart/") && (1..=70).contains(&b.len()));
    let Some(boundary) = boundary else { return hash(head.into_iter().chain([body])) };
    let mut pieces = Vec::new();
    let (mut start, mut at) = (0, 0);
    while at < body.len() {
        if body[at..].starts_with(boundary.as_bytes()) {
            pieces.push(&body[start..at]);
            at += boundary.len();
            start = at;
        } else {
            at += 1;
        }
    }
    pieces.push(&body[start..]);
    hash(head.into_iter().chain(pieces))
}
