use super::{Middleware, Next};
use crate::request::Request;
use crate::response::Response;
use futures_util::future::BoxFuture;
use http::{HeaderName, HeaderValue};
use std::sync::Arc;

/// Sets security-related response headers with sensible defaults:
///
/// - `X-Content-Type-Options: nosniff`
/// - `X-Frame-Options: SAMEORIGIN`
/// - `Referrer-Policy: strict-origin-when-cross-origin`
/// - `Cross-Origin-Opener-Policy: same-origin`
/// - `Permissions-Policy: camera=(), microphone=(), geolocation=()`
/// - `Strict-Transport-Security` (opt-in with [`SecureHeaders::hsts`])
/// - `Content-Security-Policy` (opt-in with [`SecureHeaders::csp`])
#[derive(Debug, Clone)]
pub struct SecureHeaders {
    headers: Arc<Vec<(HeaderName, HeaderValue)>>,
}

/// Create the [`SecureHeaders`] middleware.
pub fn secure_headers() -> SecureHeaders {
    let defaults = [
        ("x-content-type-options", "nosniff"),
        ("x-frame-options", "SAMEORIGIN"),
        ("referrer-policy", "strict-origin-when-cross-origin"),
        ("cross-origin-opener-policy", "same-origin"),
        ("permissions-policy", "camera=(), microphone=(), geolocation=()"),
    ];
    SecureHeaders {
        headers: Arc::new(
            defaults
                .iter()
                .map(|(k, v)| (HeaderName::from_static(k), HeaderValue::from_static(v)))
                .collect(),
        ),
    }
}

impl SecureHeaders {
    /// Set (or replace) a header.
    pub fn set(mut self, name: &'static str, value: &str) -> Self {
        if let Ok(v) = HeaderValue::from_str(value) {
            let name = HeaderName::from_static(name);
            let h = Arc::make_mut(&mut self.headers);
            h.retain(|(k, _)| k != name);
            h.push((name, v));
        }
        self
    }
    /// Enable HSTS with the given max-age in seconds (includes subdomains).
    pub fn hsts(self, max_age_secs: u64) -> Self {
        self.set("strict-transport-security", &format!("max-age={max_age_secs}; includeSubDomains"))
    }
    /// Set a Content-Security-Policy.
    pub fn csp(self, policy: &str) -> Self {
        self.set("content-security-policy", policy)
    }
    /// Set `X-Frame-Options` (e.g. `DENY`).
    pub fn frame_options(self, v: &str) -> Self {
        self.set("x-frame-options", v)
    }
}

impl Middleware for SecureHeaders {
    fn handle(&self, req: Request, next: Next) -> BoxFuture<'static, Response> {
        let headers = self.headers.clone();
        Box::pin(async move {
            let mut res = next(req).await;
            for (k, v) in headers.iter() {
                if !res.headers().contains_key(k) {
                    res.headers_mut().insert(k.clone(), v.clone());
                }
            }
            res
        })
    }
}
