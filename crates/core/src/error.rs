//! The framework error type.
//!
//! [`Error`] carries an HTTP status, a machine readable code and a human
//! readable message. Returning it from a handler produces a clean JSON
//! response:
//!
//! ```json
//! {"error": {"status": 404, "code": "not_found", "message": "User 7 not found"}}
//! ```
//!
//! Any `std::error::Error` converts into an `Error` with `?` (as a 500).
//! In production, messages of 5xx errors are replaced by a generic text and
//! their details are left out, so internals never leak; in development both
//! are shown.

use crate::body::BoxError;
use crate::response::{IntoResponse, Response};
use http::{header, HeaderName, HeaderValue, StatusCode};
use std::borrow::Cow;
use std::fmt;

/// Convenient result alias using the framework [`Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// The framework error type. See the [module docs](self).
///
/// Internally boxed so `Result<T, Error>` stays pointer-sized.
pub struct Error {
    inner: Box<Inner>,
}

struct Inner {
    status: StatusCode,
    code: Cow<'static, str>,
    message: String,
    details: Option<serde_json::Value>,
    source: Option<BoxError>,
    headers: Vec<(HeaderName, HeaderValue)>,
}

/// Information about an error attached to a response's extensions, used by
/// the development error page renderer.
#[derive(Clone, Debug)]
pub struct ErrorReport {
    /// HTTP status of the error.
    pub status: StatusCode,
    /// The machine readable code.
    pub code: String,
    /// The full (unredacted) message.
    pub message: String,
    /// Chain of source error messages.
    pub sources: Vec<String>,
    /// Structured details, if any.
    pub details: Option<serde_json::Value>,
}

fn default_code(status: StatusCode) -> &'static str {
    match status.as_u16() {
        400 => "bad_request",
        401 => "unauthorized",
        403 => "forbidden",
        404 => "not_found",
        405 => "method_not_allowed",
        408 => "request_timeout",
        409 => "conflict",
        413 => "payload_too_large",
        415 => "unsupported_media_type",
        419 => "csrf_token_mismatch",
        422 => "validation_failed",
        429 => "too_many_requests",
        500 => "internal_error",
        502 => "bad_gateway",
        503 => "service_unavailable",
        504 => "gateway_timeout",
        s if s >= 500 => "server_error",
        _ => "error",
    }
}

impl Error {
    /// Create an error with a status and message.
    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            inner: Box::new(Inner {
                status,
                code: Cow::Borrowed(default_code(status)),
                message: message.into(),
                details: None,
                source: None,
                headers: Vec::new(),
            }),
        }
    }

    /// 400 Bad Request.
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message)
    }
    /// 401 Unauthorized.
    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, message)
    }
    /// 403 Forbidden.
    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, message)
    }
    /// 404 Not Found.
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, message)
    }
    /// 409 Conflict.
    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, message)
    }
    /// 422 Unprocessable Entity.
    pub fn unprocessable(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, message)
    }
    /// 429 Too Many Requests.
    pub fn too_many_requests(message: impl Into<String>) -> Self {
        Self::new(StatusCode::TOO_MANY_REQUESTS, message)
    }
    /// 500 Internal Server Error.
    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, message)
    }
    /// 503 Service Unavailable.
    pub fn unavailable(message: impl Into<String>) -> Self {
        Self::new(StatusCode::SERVICE_UNAVAILABLE, message)
    }

    /// Wrap an arbitrary error as a 500 (and a
    /// [`TooManyAttempts`](crate::rate_limit::TooManyAttempts) as a 429).
    pub fn from_err<E: Into<BoxError>>(err: E) -> Self {
        let err = err.into();
        if let Some(limited) = err.downcast_ref::<crate::rate_limit::TooManyAttempts>() {
            let mut e = limited.to_error();
            e.inner.source = Some(err);
            return e;
        }
        let mut e = Self::internal(err.to_string());
        e.inner.source = Some(err);
        e
    }

    /// Override the machine readable code.
    pub fn with_code(mut self, code: impl Into<Cow<'static, str>>) -> Self {
        self.inner.code = code.into();
        self
    }

    /// Override the status code (keeps the code string unless it was the default).
    pub fn with_status(mut self, status: StatusCode) -> Self {
        if self.inner.code == default_code(self.inner.status) {
            self.inner.code = Cow::Borrowed(default_code(status));
        }
        self.inner.status = status;
        self
    }

    /// Attach structured details (included in the JSON response; for 5xx
    /// errors only in development).
    pub fn with_details(mut self, details: serde_json::Value) -> Self {
        self.inner.details = Some(details);
        self
    }

    /// Attach a source error.
    pub fn with_source<E: Into<BoxError>>(mut self, source: E) -> Self {
        self.inner.source = Some(source.into());
        self
    }

    /// Add a header to the error response.
    pub fn with_header(mut self, name: HeaderName, value: HeaderValue) -> Self {
        self.inner.headers.push((name, value));
        self
    }

    /// The HTTP status.
    pub fn status(&self) -> StatusCode {
        self.inner.status
    }
    /// The machine readable code.
    pub fn code(&self) -> &str {
        &self.inner.code
    }
    /// The human readable message.
    pub fn message(&self) -> &str {
        &self.inner.message
    }
    /// Structured details.
    pub fn details(&self) -> Option<&serde_json::Value> {
        self.inner.details.as_ref()
    }
    /// Whether this error was caused by a `T`, for example
    /// `error.is::<LockTimeout>()`.
    pub fn is<T: std::error::Error + 'static>(&self) -> bool {
        self.inner.source.as_ref().is_some_and(|s| s.is::<T>())
    }

    /// The `T` that caused this error, for example
    /// `error.downcast_ref::<DeleteFailed>()`.
    pub fn downcast_ref<T: std::error::Error + 'static>(&self) -> Option<&T> {
        self.inner.source.as_ref().and_then(|s| s.downcast_ref::<T>())
    }

    /// The source error, if any.
    pub fn source_error(&self) -> Option<&(dyn std::error::Error + Send + Sync + 'static)> {
        self.inner.source.as_deref()
    }

    /// Build the [`ErrorReport`] for this error.
    pub fn report(&self) -> ErrorReport {
        let mut sources = Vec::new();
        let mut cur: Option<&(dyn std::error::Error + 'static)> =
            self.inner.source.as_deref().map(|e| e as &(dyn std::error::Error + 'static));
        while let Some(e) = cur {
            sources.push(e.to_string());
            cur = e.source();
        }
        ErrorReport {
            status: self.inner.status,
            code: self.inner.code.to_string(),
            message: self.inner.message.clone(),
            sources,
            details: self.inner.details.clone(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({}): {}", self.inner.status.as_u16(), self.inner.code, self.inner.message)
    }
}

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Error")
            .field("status", &self.inner.status)
            .field("code", &self.inner.code)
            .field("message", &self.inner.message)
            .field("details", &self.inner.details)
            .field("source", &self.inner.source)
            .finish()
    }
}

impl<E> From<E> for Error
where
    E: std::error::Error + Send + Sync + 'static,
{
    fn from(err: E) -> Self {
        Error::from_err(err)
    }
}

#[derive(serde::Serialize)]
struct WireError<'a> {
    status: u16,
    code: &'a str,
    message: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    details: Option<&'a serde_json::Value>,
}

#[derive(serde::Serialize)]
struct Wire<'a> {
    error: WireError<'a>,
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let status = self.inner.status;
        if status.is_server_error() {
            return self.into_response_slow();
        }
        let body = serde_json::to_vec(&Wire {
            error: WireError {
                status: status.as_u16(),
                code: &self.inner.code,
                message: &self.inner.message,
                details: self.inner.details.as_ref(),
            },
        })
        .unwrap_or_default();
        let mut res = http::Response::new(crate::body::Body::from(body));
        *res.status_mut() = status;
        res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
        let inner = *self.inner;
        for (k, v) in inner.headers {
            res.headers_mut().append(k, v);
        }
        res.extensions_mut().insert(ErrorReport {
            status,
            code: inner.code.into_owned(),
            message: inner.message,
            sources: Vec::new(),
            details: inner.details,
        });
        res
    }
}

impl Error {
    /// 5xx path: logs the error, and hides its message and details outside development.
    fn into_response_slow(self) -> Response {
        let report = self.report();
        let expose = !self.inner.status.is_server_error() || crate::config::is_dev();
        if self.inner.status.is_server_error() {
            tracing::error!(
                status = self.inner.status.as_u16(),
                code = %self.inner.code,
                sources = ?report.sources,
                "{}",
                self.inner.message
            );
        }
        let message = if expose {
            self.inner.message.clone()
        } else {
            self.inner.status.canonical_reason().unwrap_or("Server Error").to_string()
        };
        let mut err = serde_json::json!({
            "status": self.inner.status.as_u16(),
            "code": self.inner.code,
            "message": message,
        });
        if let (true, Some(details), Some(obj)) = (expose, &self.inner.details, err.as_object_mut()) {
            obj.insert("details".into(), details.clone());
        }
        let body = serde_json::json!({ "error": err }).to_string();
        let mut res = http::Response::new(crate::body::Body::from(body));
        *res.status_mut() = self.inner.status;
        res.headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
        for (k, v) in self.inner.headers {
            res.headers_mut().append(k, v);
        }
        res.extensions_mut().insert(report);
        res
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn renders_json() {
        let res = Error::not_found("nope").into_response();
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
        let body = res.into_body().to_text().await.unwrap_or_default();
        let v: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
        assert_eq!(v["error"]["code"], "not_found");
        assert_eq!(v["error"]["message"], "nope");
    }

    #[test]
    fn converts_std_errors() {
        fn io() -> Result<()> {
            Err(std::io::Error::other("disk"))?;
            Ok(())
        }
        let e = io().err().map(|e| e.status());
        assert_eq!(e, Some(StatusCode::INTERNAL_SERVER_ERROR));
    }

    #[test]
    fn with_status_updates_default_code() {
        let e = Error::bad_request("x").with_status(StatusCode::NOT_FOUND);
        assert_eq!(e.code(), "not_found");
    }
}
