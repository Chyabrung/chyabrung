//! Middleware using the `next(req)` pattern.
//!
//! A middleware is any `async fn(Request, Next) -> impl IntoResponse`:
//!
//! ```
//! # use chyabrung_core::prelude::*;
//! async fn add_header(req: Request, next: Next) -> Response {
//!     let mut res = next(req).await;
//!     res.headers_mut().insert("x-powered-by", "chyabrung".parse().unwrap());
//!     res
//! }
//! let app = App::new().middleware(add_header).routes(|route| {
//!     route.get("/", || async { "hi" });
//! });
//! ```
//!
//! Built-in middleware: [`logger`], [`cors`], [`compression`],
//! [`rate_limit`], [`request_id`], [`timeout`] and [`secure_headers`].

mod compression;
mod cors;
mod logger;
pub(crate) mod rate_limit;
mod request_id;
mod secure_headers;
mod timeout;

pub use compression::{compression, Compression};
pub use cors::{cors, Cors};
pub use logger::{logger, Logger};
pub use rate_limit::{rate_limit, RateLimit, RateLimitStore};
pub use request_id::{request_id, RequestId, RequestIdMiddleware};
pub use secure_headers::{secure_headers, SecureHeaders};
pub use timeout::{timeout, Timeout};

use crate::handler::Endpoint;
use crate::request::Request;
use crate::response::{IntoResponse, Response};
use futures_util::future::BoxFuture;
use std::future::Future;
use std::sync::Arc;

/// The rest of the middleware chain. Call it like a function: `next(req).await`.
pub type Next = Box<dyn FnOnce(Request) -> BoxFuture<'static, Response> + Send>;

/// A middleware component.
///
/// Implemented automatically for `Fn(Request, Next) -> impl Future<Output = impl IntoResponse>`.
pub trait Middleware: Send + Sync + 'static {
    /// Handle the request, optionally calling `next`.
    fn handle(&self, req: Request, next: Next) -> BoxFuture<'static, Response>;

    /// A short name shown by `chy routes`. Defaults to the type or function
    /// name in snake case (`Cors` → `cors`, `async fn auth` → `auth`).
    fn name(&self) -> String {
        short_type_name(std::any::type_name::<Self>())
    }
}

/// `chyabrung_auth::guard::guest_only::{{closure}}` → `guest_only`,
/// `chyabrung_core::middleware::cors::Cors` → `cors`,
/// `my_app::RequestIdMiddleware<T>` → `request_id`.
pub fn short_type_name(full: &str) -> String {
    // Drop generic arguments.
    let base = match full.find('<') {
        Some(i) => &full[..i],
        None => full,
    };
    let last = base
        .split("::")
        .filter(|s| !s.is_empty() && !s.starts_with('{'))
        .last()
        .unwrap_or(base);
    let last = if last.len() > "Middleware".len() { last.strip_suffix("Middleware").unwrap_or(last) } else { last };
    let mut out = String::new();
    for (i, c) in last.chars().enumerate() {
        if c.is_uppercase() {
            if i > 0 && !out.ends_with('_') {
                out.push('_');
            }
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// Names of a middleware chain, outermost first.
pub(crate) fn chain_names(chain: &[BoxMiddleware]) -> Vec<String> {
    chain.iter().map(|m| m.name()).collect()
}

impl<F, Fut, R> Middleware for F
where
    F: Fn(Request, Next) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = R> + Send + 'static,
    R: IntoResponse,
{
    fn handle(&self, req: Request, next: Next) -> BoxFuture<'static, Response> {
        let fut = (self)(req, next);
        Box::pin(async move { fut.await.into_response() })
    }
}

/// A shared middleware.
pub type BoxMiddleware = Arc<dyn Middleware>;

/// Run `req` through `chain[idx..]` and finally `endpoint`.
pub(crate) fn run_chain(
    chain: Arc<[BoxMiddleware]>,
    idx: usize,
    endpoint: Endpoint,
    req: Request,
) -> BoxFuture<'static, Response> {
    match chain.get(idx).cloned() {
        None => endpoint(req),
        Some(mw) => {
            let next: Next = Box::new(move |req| run_chain(chain, idx + 1, endpoint, req));
            mw.handle(req, next)
        }
    }
}

/// Wrap an endpoint with a middleware chain.
pub(crate) fn wrap(chain: Vec<BoxMiddleware>, endpoint: Endpoint) -> Endpoint {
    if chain.is_empty() {
        return endpoint;
    }
    let chain: Arc<[BoxMiddleware]> = chain.into();
    Arc::new(move |req| run_chain(chain.clone(), 0, endpoint.clone(), req))
}

/// Create a middleware from a closure (identity helper that improves type inference).
pub fn from_fn<F, Fut, R>(f: F) -> F
where
    F: Fn(Request, Next) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = R> + Send + 'static,
    R: IntoResponse,
{
    f
}

#[cfg(test)]
mod name_tests {
    use super::short_type_name;

    #[test]
    fn short_names() {
        assert_eq!(short_type_name("chyabrung_core::middleware::cors::Cors"), "cors");
        assert_eq!(short_type_name("chyabrung_core::middleware::request_id::RequestIdMiddleware"), "request_id");
        assert_eq!(short_type_name("chyabrung_auth::guard::guest_only::{{closure}}"), "guest_only");
        assert_eq!(short_type_name("my_app::auth"), "auth");
        assert_eq!(short_type_name("my_app::Wrap<my_app::Inner>"), "wrap");
    }
}
