use super::{Middleware, Next};
use crate::error::Error;
use crate::request::Request;
use crate::response::{IntoResponse, Response};
use futures_util::future::BoxFuture;
use http::StatusCode;
use std::time::Duration;

/// Abort handlers that take longer than a duration with `503 Service
/// Unavailable`. A `408` would blame the visitor, and some browsers send the
/// request again after it.
#[derive(Debug, Clone, Copy)]
pub struct Timeout(pub Duration);

/// Create the [`Timeout`] middleware.
pub fn timeout(d: Duration) -> Timeout {
    Timeout(d)
}

impl Middleware for Timeout {
    fn handle(&self, req: Request, next: Next) -> BoxFuture<'static, Response> {
        let d = self.0;
        Box::pin(async move {
            match tokio::time::timeout(d, next(req)).await {
                Ok(res) => res,
                Err(_) => Error::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    format!("Request timed out after {} ms", d.as_millis()),
                )
                .into_response(),
            }
        })
    }
}
