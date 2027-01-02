//! Maintenance mode: `chy down` shows a "back soon" page, `chy up` ends it.
//!
//! `chy down` writes `storage/framework/down` (JSON). While that file
//! exists, apps built with [`App::new`](crate::App::new) answer every request
//! with `503 Service Unavailable` (an HTML page for browsers, JSON for API
//! clients), except:
//!
//! - visitors who opened the secret bypass URL (`/<secret>`, printed by
//!   `chy down`), which sets a cookie and lets them use the site normally;
//! - IP addresses given with `chy down --allow 203.0.113.7`;
//! - paths listed with [`Maintenance::except`] (health checks, webhooks);
//! - requests accepted by an [`Maintenance::allow`] rule, such as logged-in
//!   admins: `.allow(chyabrung::auth::has_role("admin"))`.
//!
//! ```no_run
//! # use chyabrung_core::prelude::*;
//! # use chyabrung_core::maintenance::Maintenance;
//! App::new().maintenance(Maintenance::new().except("/health"));
//! ```
//!
//! The check runs after global middleware (so `authenticate()` has already
//! identified the user) and the file is re-read at most once per second.

use crate::body::Body;
use crate::dev_page::escape;
use crate::handler::Endpoint;
use crate::proxy::{parse_ip, proxy_client_ip, TrustedProxy};
use crate::request::{Request, RequestExt};
use crate::response::Response;
use http::{header, HeaderValue, StatusCode};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The default maintenance file, relative to the app's working directory.
pub const DEFAULT_FILE: &str = "storage/framework/down";

/// Name of the bypass cookie.
pub const BYPASS_COOKIE: &str = "chy_maintenance";

/// What `chy down` writes.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct DownState {
    /// Message shown to visitors.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Seconds clients should wait before retrying (`Retry-After`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<u64>,
    /// Secret path that sets the bypass cookie (`/<secret>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<String>,
    /// IP addresses let through.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<String>,
    /// When the app went down (Unix seconds).
    #[serde(default)]
    pub since: u64,
}

/// Put the app into maintenance mode by writing `file`.
pub fn down(file: &Path, state: &DownState) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let json = serde_json::to_string_pretty(state).map_err(std::io::Error::other)?;
    std::fs::write(file, json)
}

/// Leave maintenance mode. Returns whether the app was down.
pub fn up(file: &Path) -> std::io::Result<bool> {
    match std::fs::remove_file(file) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// Read the maintenance state, if the app is down.
pub fn read(file: &Path) -> Option<DownState> {
    let s = std::fs::read_to_string(file).ok()?;
    // An empty or hand-written file still means "down".
    Some(serde_json::from_str(&s).unwrap_or_default())
}

type AllowFn = Arc<dyn Fn(&Request) -> bool + Send + Sync>;
type PageFn = Arc<dyn Fn(&DownState) -> String + Send + Sync>;
/// The last read of the file and when it happened.
type Cached = Arc<Mutex<Option<(Instant, Option<Arc<DownState>>)>>>;

/// Maintenance-mode settings. See the [module docs](self).
#[derive(Clone)]
pub struct Maintenance {
    file: PathBuf,
    allow: Vec<AllowFn>,
    except: Vec<String>,
    page: Option<PageFn>,
    trust_proxy: bool,
}

impl std::fmt::Debug for Maintenance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Maintenance").field("file", &self.file).field("except", &self.except).finish_non_exhaustive()
    }
}

impl Default for Maintenance {
    fn default() -> Self {
        Self::new()
    }
}

impl Maintenance {
    /// Watch the default file (`storage/framework/down`).
    pub fn new() -> Self {
        Self { file: PathBuf::from(DEFAULT_FILE), allow: Vec::new(), except: Vec::new(), page: None, trust_proxy: false }
    }

    /// Read the visitor's address for `chy down --allow <ip>` from the
    /// reverse proxy's `X-Real-IP` / `X-Forwarded-For` headers, for a proxy
    /// on another machine. A proxy on the same machine (like the Nginx that
    /// `chy deploy` sets up) is trusted without this.
    pub fn trust_proxy(mut self, on: bool) -> Self {
        self.trust_proxy = on;
        self
    }

    /// The visitor's address: the connection's, or the proxy's report of it
    /// when the connection comes from a trusted proxy.
    fn client_ip(&self, req: &Request) -> Option<std::net::IpAddr> {
        let direct = req.client_ip().map(|ip| ip.to_canonical());
        let proxy = match TrustedProxy::from_env() {
            TrustedProxy::None if self.trust_proxy || direct.is_some_and(|ip| ip.is_loopback()) => TrustedProxy::Any,
            proxy => proxy,
        };
        proxy_client_ip(req.headers(), proxy).and_then(|s| parse_ip(&s)).map(|ip| ip.to_canonical()).or(direct)
    }

    /// Watch another file.
    pub fn file(mut self, path: impl Into<PathBuf>) -> Self {
        self.file = path.into();
        self
    }

    /// Let requests through when `rule` returns true (e.g. admins).
    pub fn allow(mut self, rule: impl Fn(&Request) -> bool + Send + Sync + 'static) -> Self {
        self.allow.push(Arc::new(rule));
        self
    }

    /// Keep a path (and everything under it) reachable, e.g. `/health`.
    pub fn except(mut self, path: impl Into<String>) -> Self {
        self.except.push(path.into());
        self
    }

    /// Replace the HTML "back soon" page.
    pub fn page(mut self, render: impl Fn(&DownState) -> String + Send + Sync + 'static) -> Self {
        self.page = Some(Arc::new(render));
        self
    }

    /// Wrap the router's endpoint with the maintenance check.
    pub(crate) fn wrap(self, inner: Endpoint) -> Endpoint {
        let cfg = Arc::new(self);
        let cache: Cached = Arc::new(Mutex::new(None));
        Arc::new(move |req: Request| {
            let state = {
                let mut c = cache.lock().unwrap_or_else(|e| e.into_inner());
                match &*c {
                    Some((at, s)) if at.elapsed() < Duration::from_secs(1) => s.clone(),
                    _ => {
                        let s = read(&cfg.file).map(Arc::new);
                        *c = Some((Instant::now(), s.clone()));
                        s
                    }
                }
            };
            let Some(state) = state else { return inner(req) };
            match cfg.decide(&req, &state) {
                Decision::Pass => inner(req),
                Decision::SetCookie(secret) => Box::pin(async move { bypass_redirect(&secret) }),
                Decision::Block => {
                    let res = cfg.blocked(&req, &state);
                    Box::pin(async move { res })
                }
            }
        })
    }

    fn decide(&self, req: &Request, state: &DownState) -> Decision {
        let path = req.uri().path();
        if let Some(secret) = state.secret.as_deref().filter(|s| !s.is_empty()) {
            if path.strip_prefix('/').is_some_and(|p| ct_eq(p, secret)) {
                return Decision::SetCookie(secret.to_string());
            }
            if cookie(req, BYPASS_COOKIE).is_some_and(|c| ct_eq(&c, secret)) {
                return Decision::Pass;
            }
        }
        if self.except.iter().any(|e| path == e || path.starts_with(&format!("{}/", e.trim_end_matches('/')))) {
            return Decision::Pass;
        }
        if let Some(ip) = self.client_ip(req) {
            if state.allow.iter().any(|a| parse_ip(a).is_some_and(|x| x.to_canonical() == ip)) {
                return Decision::Pass;
            }
        }
        if self.allow.iter().any(|f| f(req)) {
            return Decision::Pass;
        }
        Decision::Block
    }

    fn blocked(&self, req: &Request, state: &DownState) -> Response {
        let message = state.message.clone().unwrap_or_else(|| "We're doing some maintenance. We'll be back soon.".into());
        let mut res = if req.wants_html() {
            let html = match &self.page {
                Some(f) => f(state),
                None => default_page(&message),
            };
            let mut r = Response::new(Body::from(html));
            r.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
            r
        } else {
            let body = serde_json::json!({ "error": { "status": 503, "code": "maintenance", "message": message } });
            let mut r = Response::new(Body::from(body.to_string()));
            r.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
            r
        };
        *res.status_mut() = StatusCode::SERVICE_UNAVAILABLE;
        if let Some(v) = state.retry.and_then(|s| HeaderValue::from_str(&s.to_string()).ok()) {
            res.headers_mut().insert(header::RETRY_AFTER, v);
        }
        res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        res
    }
}

enum Decision {
    Pass,
    SetCookie(String),
    Block,
}

fn bypass_redirect(secret: &str) -> Response {
    let mut res = Response::new(Body::empty());
    *res.status_mut() = StatusCode::FOUND;
    res.headers_mut().insert(header::LOCATION, HeaderValue::from_static("/"));
    let secure = if crate::config::is_local() { "" } else { "; Secure" };
    let cookie = format!("{BYPASS_COOKIE}={secret}; Path=/; HttpOnly; SameSite=Lax; Max-Age=43200{secure}");
    if let Ok(v) = HeaderValue::from_str(&cookie) {
        res.headers_mut().insert(header::SET_COOKIE, v);
    }
    res
}

fn cookie(req: &Request, name: &str) -> Option<String> {
    req.headers().get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok()).find_map(|h| {
        h.split(';').find_map(|kv| {
            let (k, v) = kv.trim().split_once('=')?;
            (k == name).then(|| v.to_string())
        })
    })
}

/// Constant-time comparison, so the secret cannot be guessed by timing.
fn ct_eq(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn default_page(message: &str) -> String {
    let message = escape(message);
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Back soon</title>
<style>
  :root {{ color-scheme: light dark; }}
  body {{ margin: 0; min-height: 100vh; display: grid; place-items: center; font: 16px/1.6 system-ui, -apple-system, "Segoe UI", sans-serif; background: Canvas; color: CanvasText; }}
  main {{ max-width: 32rem; padding: 2rem; text-align: center; }}
  h1 {{ font-size: 1.75rem; margin: 0 0 .5rem; }}
  p {{ margin: 0; opacity: .75; }}
</style>
</head>
<body>
<main>
  <h1>Back soon</h1>
  <p>{message}</p>
</main>
</body>
</html>"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowed_ip_is_read_through_a_local_proxy_only() {
        let state = DownState { message: None, retry: None, secret: None, allow: vec!["203.0.113.7".into()], since: 1 };
        let req = |peer: &str, real_ip: &str| {
            let mut r = http::Request::builder().uri("/").header("x-real-ip", real_ip).body(Body::empty()).unwrap();
            r.extensions_mut().insert(crate::request::ConnectInfo(format!("{peer}:5000").parse().unwrap()));
            r
        };
        let m = Maintenance::new();
        // Nginx on the same machine reports the visitor's address.
        assert!(matches!(m.decide(&req("127.0.0.1", "203.0.113.7"), &state), Decision::Pass));
        // A remote client cannot claim an allowed address with a header.
        assert!(matches!(m.decide(&req("198.51.100.1", "203.0.113.7"), &state), Decision::Block));
        assert!(matches!(m.clone().trust_proxy(true).decide(&req("10.0.0.2", "203.0.113.7"), &state), Decision::Pass));
    }

    #[test]
    fn allowed_ip_is_recognized_however_it_is_written() {
        let pass = |allowed: &str, peer: &str, real_ip: Option<&str>| {
            let state = DownState { message: None, retry: None, secret: None, allow: vec![allowed.into()], since: 1 };
            let mut r = http::Request::builder().uri("/").body(Body::empty()).unwrap();
            if let Some(ip) = real_ip {
                r.headers_mut().insert("x-real-ip", ip.parse().unwrap());
            }
            r.extensions_mut().insert(crate::request::ConnectInfo(peer.parse().unwrap()));
            matches!(Maintenance::new().decide(&r, &state), Decision::Pass)
        };
        // A server that listens on `[::]` sees IPv4 visitors as `::ffff:...`.
        assert!(pass("203.0.113.7", "[::ffff:203.0.113.7]:5000", None));
        assert!(pass("::ffff:203.0.113.7", "203.0.113.7:5000", None));
        assert!(pass("203.0.113.7", "[::ffff:127.0.0.1]:5000", Some("203.0.113.7")));
        // Some proxies add the port.
        assert!(pass("203.0.113.7", "127.0.0.1:5000", Some("203.0.113.7:41000")));
        assert!(!pass("203.0.113.7", "[::ffff:198.51.100.1]:5000", Some("203.0.113.7")));
    }

    #[test]
    fn down_and_up_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("framework/down");
        assert!(read(&f).is_none());
        let s = DownState { message: Some("Upgrading".into()), retry: Some(60), secret: Some("abc".into()), allow: vec![], since: 1 };
        down(&f, &s).unwrap();
        assert_eq!(read(&f), Some(s));
        assert!(up(&f).unwrap());
        assert!(!up(&f).unwrap());
        std::fs::write(&f, "").unwrap();
        assert_eq!(read(&f), Some(DownState::default()), "an empty file still means down");
    }

    #[test]
    fn constant_time_eq() {
        assert!(ct_eq("secret", "secret"));
        assert!(!ct_eq("secret", "secreT"));
        assert!(!ct_eq("secret", "secrets"));
    }
}
