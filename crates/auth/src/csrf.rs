//! CSRF protection.
//!
//! Each visitor gets a random token, exposed to handlers as [`CsrfToken`] and
//! copied into the `chy_csrf` cookie so JavaScript can read it. Unsafe
//! requests (`POST`, `PUT`, `PATCH`, `DELETE`) must echo it in the
//! `X-CSRF-Token` header or a `_token` form field, otherwise they are
//! rejected with `419`. Requests carrying a `Bearer` token (APIs) and exempt
//! path prefixes are skipped.
//!
//! In a page the token looks different for every address and hour. Otherwise
//! somebody who sees the size of compressed answers could find it out letter by
//! letter, with guesses in the address (the "BREACH" attack). For the same
//! address it stays the same, so an unchanged page is still a `304`.
//!
//! With [`sessions`](crate::sessions) added before `csrf()`, the token is kept
//! in the session and compared with that, so a `chy_csrf` cookie planted by
//! another subdomain is never trusted, and logging in issues a new token.
//! Without sessions the cookie itself is the reference (double-submit), which
//! a sibling subdomain able to set cookies could defeat.

use crate::crypto::{constant_time_eq, random_token};
use crate::identity::Identity;
use crate::session::{FromSession, Session};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use chyabrung_core::middleware::{Middleware, Next};
use chyabrung_core::{
    Body, Cookie, Cookies, Error, Multipart, IntoResponse, IntoResponseParts, Request, RequestExt, Response,
    SameSite,
};
use futures_util::future::BoxFuture;
use http::{Method, StatusCode};
use sha2::{Digest, Sha256};

pub use chyabrung_core::form::CsrfToken;

/// CSRF middleware.
#[derive(Debug, Clone)]
pub struct Csrf {
    cookie: String,
    exempt: Vec<String>,
    secure: bool,
}

/// Create the CSRF middleware.
pub fn csrf() -> Csrf {
    Csrf { cookie: "chy_csrf".into(), exempt: Vec::new(), secure: !chyabrung_core::config::is_local() }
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

/// Where the token lives in the session.
pub(crate) const SESSION_KEY: &str = "_csrf";

/// Random bytes per token; base64url-encoded this is 43 characters.
const TOKEN_BYTES: usize = 32;

/// Whether `t` has the exact shape of a token issued by [`random_token`].
fn is_valid_token(t: &str) -> bool {
    t.len() == 43 && t.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// How the token looks in the page at `address`: a mask, and the token under it.
fn masked(token: &str, address: &str) -> String {
    let Ok(raw) = URL_SAFE_NO_PAD.decode(token) else { return token.to_owned() };
    let hour = chyabrung_core::clock::now_ms() / 3_600_000;
    let mask = Sha256::new().chain_update(token).chain_update(hour.to_be_bytes()).chain_update(address).finalize();
    let hidden = raw.iter().zip(mask.iter()).map(|(a, b)| a ^ b);
    URL_SAFE_NO_PAD.encode(mask.iter().copied().chain(hidden).collect::<Vec<u8>>())
}

/// The token under its mask. The one in the cookie has none.
fn unmasked(sent: &str) -> String {
    match URL_SAFE_NO_PAD.decode(sent) {
        Ok(both) if both.len() == 2 * TOKEN_BYTES => {
            let (mask, hidden) = both.split_at(TOKEN_BYTES);
            URL_SAFE_NO_PAD.encode(mask.iter().zip(hidden).map(|(a, b)| a ^ b).collect::<Vec<u8>>())
        }
        _ => sent.to_owned(),
    }
}

/// `prefix` matches `/api` and `/api/...` but not `/apikeys`.
fn path_has_prefix(path: &str, prefix: &str) -> bool {
    let prefix = prefix.trim_end_matches('/');
    if prefix.is_empty() {
        return true;
    }
    path == prefix || path.strip_prefix(prefix).is_some_and(|rest| rest.starts_with('/'))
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
            // Only accept values shaped like tokens we issue.
            let cookie_token = Cookies::from_headers(req.headers())
                .get(&cfg.cookie)
                .filter(|t| is_valid_token(t))
                .map(str::to_owned);
            let session = req.extensions().get::<Session>().cloned();
            // The reference token: from the session when there is one, else the cookie.
            let expected = match &session {
                Some(s) => s.get::<String>(SESSION_KEY).filter(|t| is_valid_token(t)),
                None => cookie_token.clone(),
            };
            let token = expected.clone().unwrap_or_else(|| random_token(TOKEN_BYTES));
            if let (Some(s), None) = (&session, &expected) {
                let _ = s.insert(SESSION_KEY, &token);
            }

            let unsafe_method = !matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS | Method::TRACE);
            let path = req.uri().path().to_owned();
            let bearer = req.header("authorization").is_some_and(|a| a.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("bearer ")));
            // File mounts don't use the session: they check signed URLs.
            let mounted = chyabrung_core::extract::app_context(req.extensions()).is_some_and(|c| c.is_mounted(&path));
            let exempt = bearer || mounted || cfg.exempt.iter().any(|p| path_has_prefix(&path, p));

            if unsafe_method && bearer && req.extensions().get::<FromSession>().is_some() {
                // Skipping the check is only safe when the Bearer token is what
                // logs the user in, so drop the identity the session cookie gave.
                req.extensions_mut().remove::<Identity>();
                req.extensions_mut().remove::<FromSession>();
                chyabrung_core::view::share("auth", ());
            }

            if unsafe_method && !exempt {
                let Some(expected) = expected.as_deref() else { return token_mismatch() };
                let header = req.header("x-csrf-token").or_else(|| req.header("x-xsrf-token")).map(str::to_owned);
                let supplied = match header {
                    Some(h) => Some(h),
                    None => {
                        let ct = req.header("content-type").unwrap_or("").to_ascii_lowercase();
                        if ct.starts_with("application/x-www-form-urlencoded") {
                            let (parts, body) = req.into_parts();
                            let limit = chyabrung_core::request::body_limit_of(&parts.extensions);
                            let bytes = match chyabrung_core::extract::read_limited(body, limit).await {
                                Ok(b) => b,
                                Err(e) => return e.into_response(),
                            };
                            let field = serde_urlencoded::from_bytes::<Vec<(String, String)>>(&bytes)
                                .ok()
                                .and_then(|v| v.into_iter().find(|(k, _)| k == "_token").map(|(_, v)| v));
                            req = Request::from_parts(parts, Body::from(bytes));
                            field
                        } else if ct.starts_with("multipart/form-data") {
                            // Read only up to `_token` (forms put it first), so
                            // large uploads are streamed, not held in memory.
                            let (field, rebuilt) = Multipart::peek_field(req, "_token").await;
                            req = rebuilt;
                            field
                        } else {
                            None
                        }
                    }
                };
                match supplied {
                    Some(s) if constant_time_eq(&unmasked(&s), expected) => {}
                    _ => return token_mismatch(),
                }
            }

            let shown = CsrfToken(masked(&token, req.uri().path_and_query().map_or("", |a| a.as_str())));
            chyabrung_core::view::share_csrf(shown.clone());
            req.extensions_mut().insert(shown);
            let mut res = next(req).await;
            // Logging in clears the session token: issue a fresh one.
            let current = match &session {
                Some(s) => match s.get::<String>(SESSION_KEY) {
                    Some(t) => t,
                    None => {
                        let t = random_token(TOKEN_BYTES);
                        let _ = s.insert(SESSION_KEY, &t);
                        t
                    }
                },
                None => token,
            };
            if cookie_token.as_deref() != Some(current.as_str()) {
                // Readable by JS (not HttpOnly) so SPAs can send it as a header.
                Cookie::new(cfg.cookie.clone(), current).same_site(SameSite::Lax).secure(cfg.secure).apply(&mut res);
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
    fn the_token_in_a_page_depends_on_its_address() {
        let token = random_token(TOKEN_BYTES);
        let (a, b) = (masked(&token, "/search?q=a"), masked(&token, "/search?q=b"));
        assert!(a != b && !a.contains(&token) && a == masked(&token, "/search?q=a"));
        assert!(unmasked(&a) == token && unmasked(&b) == token && unmasked(&token) == token);
        assert_ne!(unmasked(&masked(&random_token(TOKEN_BYTES), "/search?q=a")), token);
        assert_eq!(unmasked("wrong"), "wrong");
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
