//! Reading request cookies and setting response cookies.

use super::FromRequestParts;
use crate::error::Result;
use crate::response::{IntoResponseParts, Response};
use http::request::Parts;
use http::{header, HeaderValue};
use std::collections::HashMap;
use std::time::Duration;

/// Cookies sent by the client.
///
/// ```
/// # use chyabrung_core::prelude::*;
/// async fn theme(cookies: Cookies) -> String {
///     cookies.get("theme").unwrap_or("light").to_string()
/// }
/// ```
#[derive(Debug, Clone, Default)]
pub struct Cookies {
    map: HashMap<String, String>,
}

impl Cookies {
    /// Parse a `Cookie` header value.
    pub fn parse(header: &str) -> Self {
        let mut map = HashMap::new();
        for pair in header.split(';') {
            let pair = pair.trim();
            if let Some((k, v)) = pair.split_once('=') {
                let v = v.trim().trim_matches('"');
                let v = percent_encoding::percent_decode_str(v).decode_utf8_lossy().into_owned();
                map.insert(k.trim().to_string(), v);
            }
        }
        Self { map }
    }

    /// Get a cookie value.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.map.get(name).map(String::as_str)
    }

    /// Iterate over all cookies.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.map.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }

    /// Read cookies from a header map.
    pub fn from_headers(headers: &http::HeaderMap) -> Self {
        let mut all = Cookies::default();
        for v in headers.get_all(header::COOKIE) {
            if let Ok(s) = v.to_str() {
                all.map.extend(Cookies::parse(s).map);
            }
        }
        all
    }
}

impl FromRequestParts for Cookies {
    async fn from_request_parts(parts: &mut Parts) -> Result<Self> {
        Ok(Cookies::from_headers(&parts.headers))
    }
}

/// The `SameSite` cookie attribute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SameSite {
    /// `SameSite=Strict`
    Strict,
    /// `SameSite=Lax`
    Lax,
    /// `SameSite=None` (requires `Secure`)
    None,
}

/// A cookie to set on the response. Use it as a response part:
///
/// ```
/// # use chyabrung_core::prelude::*;
/// async fn login() -> impl IntoResponse {
///     (Cookie::new("theme", "dark").http_only(true), "ok")
/// }
/// ```
#[derive(Debug, Clone)]
pub struct Cookie {
    name: String,
    value: String,
    path: Option<String>,
    domain: Option<String>,
    max_age: Option<Duration>,
    http_only: bool,
    secure: bool,
    same_site: Option<SameSite>,
}

const VALUE_SET: &percent_encoding::AsciiSet = &percent_encoding::CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b',')
    .add(b';')
    .add(b'\\')
    .add(b'%');

impl Cookie {
    /// A new cookie with `Path=/` and `SameSite=Lax`.
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            value: value.into(),
            path: Some("/".into()),
            domain: None,
            max_age: None,
            http_only: false,
            secure: false,
            same_site: Some(SameSite::Lax),
        }
    }

    /// A cookie that removes `name` from the browser.
    pub fn removal(name: impl Into<String>) -> Self {
        Self::new(name, "").max_age(Duration::ZERO)
    }

    /// Set the `Path`.
    pub fn path(mut self, path: impl Into<String>) -> Self {
        self.path = Some(path.into());
        self
    }
    /// Set the `Domain`.
    pub fn domain(mut self, domain: impl Into<String>) -> Self {
        self.domain = Some(domain.into());
        self
    }
    /// Set `Max-Age`.
    pub fn max_age(mut self, age: Duration) -> Self {
        self.max_age = Some(age);
        self
    }
    /// Set `HttpOnly`.
    pub fn http_only(mut self, on: bool) -> Self {
        self.http_only = on;
        self
    }
    /// Set `Secure`.
    pub fn secure(mut self, on: bool) -> Self {
        self.secure = on;
        self
    }
    /// Set `SameSite`.
    pub fn same_site(mut self, s: SameSite) -> Self {
        self.same_site = Some(s);
        self
    }
    /// The cookie name.
    pub fn name(&self) -> &str {
        &self.name
    }
    /// The cookie value.
    pub fn value(&self) -> &str {
        &self.value
    }

    /// Render as a `Set-Cookie` header value.
    pub fn to_header_value(&self) -> String {
        let mut s = format!(
            "{}={}",
            self.name,
            percent_encoding::utf8_percent_encode(&self.value, VALUE_SET)
        );
        if let Some(p) = &self.path {
            s.push_str("; Path=");
            s.push_str(p);
        }
        if let Some(d) = &self.domain {
            s.push_str("; Domain=");
            s.push_str(d);
        }
        if let Some(age) = self.max_age {
            s.push_str(&format!("; Max-Age={}", age.as_secs()));
            if age.is_zero() {
                s.push_str("; Expires=Thu, 01 Jan 1970 00:00:00 GMT");
            }
        }
        if self.http_only {
            s.push_str("; HttpOnly");
        }
        if self.secure {
            s.push_str("; Secure");
        }
        match self.same_site {
            Some(SameSite::Strict) => s.push_str("; SameSite=Strict"),
            Some(SameSite::Lax) => s.push_str("; SameSite=Lax"),
            Some(SameSite::None) => s.push_str("; SameSite=None"),
            None => {}
        }
        s
    }
}

impl IntoResponseParts for Cookie {
    fn apply(self, res: &mut Response) {
        if let Ok(v) = HeaderValue::from_str(&self.to_header_value()) {
            res.headers_mut().append(header::SET_COOKIE, v);
        }
    }
}

impl IntoResponseParts for Vec<Cookie> {
    fn apply(self, res: &mut Response) {
        for c in self {
            c.apply(res);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_render() {
        let c = Cookies::parse("a=1; b=\"two\"; c=x%20y");
        assert_eq!(c.get("a"), Some("1"));
        assert_eq!(c.get("b"), Some("two"));
        assert_eq!(c.get("c"), Some("x y"));
        let s = Cookie::new("sid", "a b").http_only(true).secure(true).to_header_value();
        assert_eq!(s, "sid=a%20b; Path=/; HttpOnly; Secure; SameSite=Lax");
    }

    #[test]
    fn removal_cookie() {
        let s = Cookie::removal("sid").to_header_value();
        assert!(s.contains("Max-Age=0"));
    }
}
