use super::{Middleware, Next};
use crate::error::Result;
use crate::extract::FromRequestParts;
use crate::request::Request;
use crate::response::Response;
use futures_util::future::BoxFuture;
use http::request::Parts;
use http::HeaderValue;

/// The id of the current request (from `X-Request-Id` or generated).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestId(pub String);

impl FromRequestParts for RequestId {
    async fn from_request_parts(parts: &mut Parts) -> Result<Self> {
        Ok(parts.extensions.get::<RequestId>().cloned().unwrap_or_else(|| RequestId(String::new())))
    }
}

/// Middleware that assigns every request an id and echoes it in `X-Request-Id`.
#[derive(Debug, Clone)]
pub struct RequestIdMiddleware {
    header: &'static str,
}

/// Create the request id middleware.
pub fn request_id() -> RequestIdMiddleware {
    RequestIdMiddleware { header: "x-request-id" }
}

impl Middleware for RequestIdMiddleware {
    fn handle(&self, mut req: Request, next: Next) -> BoxFuture<'static, Response> {
        let header = self.header;
        let id = req
            .headers()
            .get(header)
            .and_then(|v| v.to_str().ok())
            .filter(|s| !s.is_empty() && s.len() <= 128 && s.chars().all(|c| c.is_ascii_graphic()))
            .map(str::to_owned)
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        req.extensions_mut().insert(RequestId(id.clone()));
        Box::pin(async move {
            let mut res = next(req).await;
            if let Ok(v) = HeaderValue::from_str(&id) {
                res.headers_mut().insert(header, v);
            }
            res
        })
    }
}
