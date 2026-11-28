use super::{Middleware, Next};
use crate::request::Request;
use crate::response::{IntoResponse, Response};
use futures_util::future::BoxFuture;
use http::{header, HeaderValue, Method, StatusCode};
use std::sync::Arc;
use std::time::Duration;

/// Cross-Origin Resource Sharing middleware.
///
/// ```
/// # use chyabrung_core::prelude::*;
/// let app = App::new().middleware(
///     cors().allow_origin("https://example.com").allow_credentials(true),
/// );
/// ```
#[derive(Debug, Clone)]
pub struct Cors {
    inner: Arc<CorsConfig>,
}

#[derive(Debug, Clone)]
struct CorsConfig {
    origins: Vec<String>,
    any_origin: bool,
    methods: String,
    headers: Option<String>,
    expose: Option<String>,
    credentials: bool,
    max_age: Option<Duration>,
}

/// Create a permissive CORS middleware (any origin, common methods).
/// Narrow it with [`Cors::allow_origin`].
pub fn cors() -> Cors {
    Cors {
        inner: Arc::new(CorsConfig {
            origins: Vec::new(),
            any_origin: true,
            methods: "GET, POST, PUT, PATCH, DELETE, OPTIONS".into(),
            headers: None,
            expose: None,
            credentials: false,
            max_age: Some(Duration::from_secs(3600)),
        }),
    }
}

impl Cors {
    fn cfg(&mut self) -> &mut CorsConfig {
        Arc::make_mut(&mut self.inner)
    }
    /// Allow a specific origin (disables "any origin"). May be called multiple times.
    pub fn allow_origin(mut self, origin: impl Into<String>) -> Self {
        let c = self.cfg();
        c.any_origin = false;
        c.origins.push(origin.into());
        self
    }
    /// Allow any origin.
    pub fn allow_any_origin(mut self) -> Self {
        self.cfg().any_origin = true;
        self
    }
    /// Allowed methods.
    pub fn allow_methods(mut self, methods: &[Method]) -> Self {
        self.cfg().methods = methods.iter().map(Method::as_str).collect::<Vec<_>>().join(", ");
        self
    }
    /// Allowed request headers (default: mirror the request).
    pub fn allow_headers(mut self, headers: &[&str]) -> Self {
        self.cfg().headers = Some(headers.join(", "));
        self
    }
    /// Response headers exposed to the browser.
    pub fn expose_headers(mut self, headers: &[&str]) -> Self {
        self.cfg().expose = Some(headers.join(", "));
        self
    }
    /// Allow credentials (cookies). Requires explicit origins via
    /// [`allow_origin`](Self::allow_origin): with "any origin", credentialed
    /// requests are refused, because echoing every origin would let any
    /// website read your users' authenticated responses.
    pub fn allow_credentials(mut self, on: bool) -> Self {
        self.cfg().credentials = on;
        self
    }
    /// Preflight cache duration.
    pub fn max_age(mut self, d: Duration) -> Self {
        self.cfg().max_age = Some(d);
        self
    }

    fn allowed_origin(&self, origin: &str) -> Option<String> {
        let c = &self.inner;
        if c.any_origin {
            if c.credentials {
                warn_credentials_with_any_origin();
                None
            } else {
                Some("*".to_string())
            }
        } else if c.origins.iter().any(|o| o == origin) {
            Some(origin.to_string())
        } else {
            None
        }
    }
}

fn warn_credentials_with_any_origin() {
    static WARNED: std::sync::Once = std::sync::Once::new();
    WARNED.call_once(|| {
        tracing::error!(
            "cors(): allow_credentials(true) needs explicit origins (.allow_origin(\"https://...\"));              credentialed cross-origin requests are being refused"
        )
    });
}

fn set(res: &mut Response, name: header::HeaderName, value: &str) {
    if let Ok(v) = HeaderValue::from_str(value) {
        res.headers_mut().insert(name, v);
    }
}

impl Middleware for Cors {
    fn handle(&self, req: Request, next: Next) -> BoxFuture<'static, Response> {
        let this = self.clone();
        Box::pin(async move {
            let origin = req
                .headers()
                .get(header::ORIGIN)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            // With a list of origins the answer depends on `Origin`, so every
            // response (allowed or not, with or without the header) must say
            // so, or a shared cache could hand one origin's reply to another.
            let varies = !this.inner.any_origin || this.inner.credentials;
            let Some(origin) = origin else {
                let mut res = next(req).await;
                if varies {
                    res.headers_mut().append(header::VARY, HeaderValue::from_static("Origin"));
                }
                return res;
            };
            let allowed = this.allowed_origin(&origin);
            let preflight = req.method() == Method::OPTIONS
                && req.headers().contains_key(header::ACCESS_CONTROL_REQUEST_METHOD);
            let c = &this.inner;
            if preflight {
                let mut res = StatusCode::NO_CONTENT.into_response();
                if let Some(o) = &allowed {
                    set(&mut res, header::ACCESS_CONTROL_ALLOW_ORIGIN, o);
                    set(&mut res, header::ACCESS_CONTROL_ALLOW_METHODS, &c.methods);
                    let hdrs = c.headers.clone().or_else(|| {
                        req.headers()
                            .get(header::ACCESS_CONTROL_REQUEST_HEADERS)
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_owned)
                    });
                    if let Some(h) = hdrs {
                        set(&mut res, header::ACCESS_CONTROL_ALLOW_HEADERS, &h);
                    }
                    if c.credentials {
                        set(&mut res, header::ACCESS_CONTROL_ALLOW_CREDENTIALS, "true");
                    }
                    if let Some(age) = c.max_age {
                        set(&mut res, header::ACCESS_CONTROL_MAX_AGE, &age.as_secs().to_string());
                    }
                }
                set(&mut res, header::VARY, "Origin");
                return res;
            }
            let mut res = next(req).await;
            if let Some(o) = allowed {
                set(&mut res, header::ACCESS_CONTROL_ALLOW_ORIGIN, &o);
                if c.credentials {
                    set(&mut res, header::ACCESS_CONTROL_ALLOW_CREDENTIALS, "true");
                }
                if let Some(e) = &c.expose {
                    set(&mut res, header::ACCESS_CONTROL_EXPOSE_HEADERS, e);
                }
            }
            if varies {
                res.headers_mut().append(header::VARY, HeaderValue::from_static("Origin"));
            }
            res
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_never_reflect_arbitrary_origins() {
        let c = cors().allow_credentials(true);
        assert_eq!(c.allowed_origin("https://evil.example"), None);
        let c = cors().allow_origin("https://app.example").allow_credentials(true);
        assert_eq!(c.allowed_origin("https://app.example").as_deref(), Some("https://app.example"));
        assert_eq!(c.allowed_origin("https://evil.example"), None);
        assert_eq!(cors().allowed_origin("https://any.example").as_deref(), Some("*"));
    }
}
