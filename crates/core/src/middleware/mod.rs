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
//! let app = App::new().middleware(add_header).get("/", || async { "hi" });
//! ```
//!
//! Built-in middleware: [`logger`], [`cors`], [`compression`],
//! [`rate_limit`], [`request_id`], [`timeout`] and [`secure_headers`].

mod compression;
mod cors;
mod logger;
mod rate_limit;
mod request_id;
mod secure_headers;
mod timeout;

pub use compression::{compression, Compression};
pub use cors::{cors, Cors};
pub use logger::{logger, Logger};
pub use rate_limit::{rate_limit, RateLimit};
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
