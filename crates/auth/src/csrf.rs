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
    Body, Cookie, Cookies, Error, FromRequestParts, IntoResponse, IntoResponseParts, Request, RequestExt, Response,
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
        format!("<input type=\"hidden\" name=\"_token\" value=\"{}\">", self.0)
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

fn token_mismatch() -> Response {
    Error::new(StatusCode::from_u16(419).unwrap_or(StatusCode::FORBIDDEN), "CSRF token mismatch")
        .with_code("csrf_token_mismatch")
        .into_response()
}

impl Middleware for Csrf {
    fn handle(&self, mut req: Request, next: Next) -> BoxFuture<'static, Response> {
        let cfg = self.clone();
        Box::pin(async move {
            let existing = Cookies::from_headers(req.headers()).get(&cfg.cookie).map(str::to_owned);
            let token = existing.clone().filter(|t| t.len() >= 32).unwrap_or_else(|| random_token(32));
            let unsafe_method = !matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS | Method::TRACE);
            let path = req.uri().path().to_owned();
            let exempt = cfg.exempt.iter().any(|p| path.starts_with(p.as_str()))
                || req.header("authorization").map(|a| a.to_ascii_lowercase().starts_with("bearer ")).unwrap_or(false);

            if unsafe_method && !exempt {
                let Some(expected) = existing.as_deref() else { return token_mismatch() };
                let header = req.header("x-csrf-token").or_else(|| req.header("x-xsrf-token")).map(str::to_owned);
                let supplied = match header {
                    Some(h) => Some(h),
                    None if req
                        .header("content-type")
                        .map(|c| c.starts_with("application/x-www-form-urlencoded"))
                        .unwrap_or(false) =>
                    {
                        let (parts, body) = req.into_parts();
                        let bytes = match body.to_bytes_limited(chyabrung_core::request::DEFAULT_BODY_LIMIT).await {
                            Ok(b) => b,
                            Err(_) => return Error::bad_request("Unreadable form body").into_response(),
                        };
                        let field = serde_urlencoded::from_bytes::<Vec<(String, String)>>(&bytes)
                            .ok()
                            .and_then(|v| v.into_iter().find(|(k, _)| k == "_token").map(|(_, v)| v));
                        req = Request::from_parts(parts, Body::from(bytes));
                        field
                    }
                    None => None,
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
