use super::{Middleware, Next};
use crate::request::Request;
use crate::response::Response;
use futures_util::future::BoxFuture;
use std::time::Instant;
use tracing::Instrument;

/// Structured request logging via `tracing`.
///
/// Logs one line per request with method, path, status, latency and the
/// request id (if the [`request_id`](super::request_id) middleware runs first).
#[derive(Debug, Clone, Default)]
pub struct Logger {
    _priv: (),
}

/// Create the request [`Logger`] middleware.
pub fn logger() -> Logger {
    Logger::default()
}

impl Middleware for Logger {
    fn handle(&self, req: Request, next: Next) -> BoxFuture<'static, Response> {
        let method = req.method().clone();
        let path = req.uri().path().to_owned();
        let rid = req
            .extensions()
            .get::<super::RequestId>()
            .map(|r| r.0.clone())
            .unwrap_or_default();
        let span = tracing::info_span!("http", %method, %path, request_id = %rid);
        Box::pin(
            async move {
                let start = Instant::now();
                let res = next(req).await;
                let ms = start.elapsed().as_secs_f64() * 1000.0;
                let status = res.status().as_u16();
                if status >= 500 {
                    tracing::error!(target: "chyabrung::http", status, latency_ms = ms, "{method} {path} -> {status}");
                } else if status >= 400 {
                    tracing::warn!(target: "chyabrung::http", status, latency_ms = ms, "{method} {path} -> {status}");
                } else {
                    tracing::info!(target: "chyabrung::http", status, latency_ms = ms, "{method} {path} -> {status}");
                }
                res
            }
            .instrument(span),
        )
    }
}
