//! CSRF protection (double-submit cookie).
//!
//! A random token is stored in the `chy_csrf` cookie and exposed to handlers
//! as [`CsrfToken`]. Unsafe requests (`POST`, `PUT`, `PATCH`, `DELETE`) must
//! echo it in the `X-CSRF-Token` header or a `_token` form field, otherwise
//! they are rejected with `419`. Requests carrying a `Bearer` token (APIs)
//! and exempt path prefixes are skipped.

use crate::crypto::{constant_time_eq, random_token};
use chyabrung_core::middleware::{Middleware, Next};
use chyabrung_core::{
    Body, Cookie, Cookies, Error, FromRequest, FromRequestParts, Multipart, IntoResponse, IntoResponseParts, Request, RequestExt, Response,
    Result, SameSite,
};
use futures_util::future::BoxFuture;
use http::request::Parts;
use http::{Method, StatusCode};

/// The CSRF token for the current request; render it into forms.
#[derive(Debug, Clone)]
pub struct CsrfToken(pub String);

impl CsrfToken {
    /// A hidden form input with the token.
    pub fn field(&self) -> String {
        format!("<input type=\"hidden\" name=\"_token\" value=\"{}\">", chyabrung_core::dev_page::escape(&self.0))
    }
}

impl FromRequestParts for CsrfToken {
    async fn from_request_parts(parts: &mut Parts) -> Result<Self> {
        parts
            .extensions
            .get::<CsrfToken>()
            .cloned()
            .ok_or_else(|| Error::internal("No CSRF token: add `.middleware(csrf())` to your app"))
    }
}

/// CSRF middleware.
#[derive(Debug, Clone)]
pub struct Csrf {
    cookie: String,
    exempt: Vec<String>,
    secure: bool,
}

/// Create the CSRF middleware.
pub fn csrf() -> Csrf {
    Csrf { cookie: "chy_csrf".into(), exempt: Vec::new(), secure: chyabrung_core::config::is_production() }
}

impl Csrf {
    /// Skip paths starting with `prefix` (e.g. `/api`, `/webhooks`).
    pub fn exempt(mut self, prefix: impl Into<String>) -> Self {
        self.exempt.push(prefix.into());
        self
    }
    /// Force the `Secure` cookie flag.
    pub fn secure(mut self, on: bool) -> Self {
        self.secure = on;
        self
    }
}

/// Random bytes per token; base64url-encoded this is 43 characters.
const TOKEN_BYTES: usize = 32;

/// Whether `t` has the exact shape of a token issued by [`random_token`].
fn is_valid_token(t: &str) -> bool {
    t.len() == 43 && t.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// `prefix` matches `/api` and `/api/...` but not `/apikeys`.
fn path_has_prefix(path: &str, prefix: &str) -> bool {
    let prefix = prefix.trim_end_matches('/');
    if prefix.is_empty() {
        return true;
    }
    path == prefix || path.strip_prefix(prefix).is_some_and(|rest| rest.starts_with('/'))
}

/// Find the `_token` field in a buffered multipart body.
async fn multipart_token(parts: &Parts, bytes: chyabrung_core::reexports::bytes::Bytes) -> Option<String> {
    let mut b = http::Request::builder().method(parts.method.clone()).uri(parts.uri.clone());
    if let Some(ct) = parts.headers.get(http::header::CONTENT_TYPE) {
        b = b.header(http::header::CONTENT_TYPE, ct.clone());
    }
    let req = b.body(Body::from(bytes)).ok()?;
    let mut mp = <Multipart as FromRequest>::from_request(req).await.ok()?;
    while let Ok(Some(field)) = mp.next_field().await {
        if field.name() == Some("_token") {
            return field.text().await.ok();
        }
    }
    None
}

fn token_mismatch() -> Response {
    Error::new(StatusCode::from_u16(419).unwrap_or(StatusCode::FORBIDDEN), "CSRF token mismatch")
        .with_code("csrf_token_mismatch")
        .into_response()
}

impl Middleware for Csrf {
    fn handle(&self, mut req: Request, next: Next) -> BoxFuture<'static, Response> {
        let cfg = self.clone();
        Box::pin(async move {
            // Only accept tokens we could have issued: a cookie planted by another
            // (sub)domain must never reach the page unchecked.
            let existing = Cookies::from_headers(req.headers())
                .get(&cfg.cookie)
                .filter(|t| is_valid_token(t))
                .map(str::to_owned);
            let token = existing.clone().unwrap_or_else(|| random_token(TOKEN_BYTES));
            let unsafe_method = !matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS | Method::TRACE);
            let path = req.uri().path().to_owned();
            let exempt = cfg.exempt.iter().any(|p| path_has_prefix(&path, p))
                || req.header("authorization").map(|a| a.to_ascii_lowercase().starts_with("bearer ")).unwrap_or(false);

            if unsafe_method && !exempt {
                let Some(expected) = existing.as_deref() else { return token_mismatch() };
                let header = req.header("x-csrf-token").or_else(|| req.header("x-xsrf-token")).map(str::to_owned);
                let supplied = match header {
                    Some(h) => Some(h),
                    None => {
                        let ct = req.header("content-type").unwrap_or("").to_ascii_lowercase();
                        let form = ct.starts_with("application/x-www-form-urlencoded");
                        let multipart = ct.starts_with("multipart/form-data");
                        if form || multipart {
                            let (parts, body) = req.into_parts();
                            let limit = chyabrung_core::request::body_limit_of(&parts.extensions);
                            let bytes = match body.to_bytes_limited(limit).await {
                                Ok(b) => b,
                                Err(_) => return Error::bad_request("Unreadable form body").into_response(),
                            };
                            let field = if form {
                                serde_urlencoded::from_bytes::<Vec<(String, String)>>(&bytes)
                                    .ok()
                                    .and_then(|v| v.into_iter().find(|(k, _)| k == "_token").map(|(_, v)| v))
                            } else {
                                multipart_token(&parts, bytes.clone()).await
                            };
                            req = Request::from_parts(parts, Body::from(bytes));
                            field
                        } else {
                            None
                        }
                    }
                };
                match supplied {
                    Some(s) if constant_time_eq(&s, expected) => {}
                    _ => return token_mismatch(),
                }
            }

            req.extensions_mut().insert(CsrfToken(token.clone()));
            let mut res = next(req).await;
            if existing.as_deref() != Some(token.as_str()) {
                // Readable by JS (not HttpOnly) so SPAs can send it as a header.
                Cookie::new(cfg.cookie.clone(), token).same_site(SameSite::Lax).secure(cfg.secure).apply(&mut res);
            }
            res
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_shape() {
        assert!(is_valid_token(&random_token(TOKEN_BYTES)));
        assert!(!is_valid_token("short"));
        assert!(!is_valid_token(&format!("\"><script>alert(1)</script>{}", "a".repeat(20))));
    }

    #[test]
    fn field_is_escaped() {
        let f = CsrfToken("\"><b>".into()).field();
        assert!(!f.contains("<b>"));
        assert!(f.contains("&quot;&gt;&lt;b&gt;"));
    }

    #[test]
    fn exempt_matches_whole_segments() {
        assert!(path_has_prefix("/api", "/api"));
        assert!(path_has_prefix("/api/users", "/api"));
        assert!(path_has_prefix("/api/users", "/api/"));
        assert!(!path_has_prefix("/apikeys", "/api"));
    }
}
