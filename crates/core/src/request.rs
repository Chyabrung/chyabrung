//! Request types and helpers.

use crate::body::Body;
use std::net::SocketAddr;

/// An HTTP request with a Chyabrung [`Body`].
pub type Request<B = Body> = http::Request<B>;

/// Path parameters captured by the router, in declaration order.
#[derive(Debug, Clone, Default)]
pub struct PathParams(pub Vec<(String, String)>);

impl PathParams {
    /// Look up a parameter by name.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
}

/// The route pattern that matched the request (e.g. `/users/{id}`).
#[derive(Debug, Clone)]
pub struct MatchedPath(pub std::sync::Arc<str>);

/// Remote address of the client connection.
#[derive(Debug, Clone, Copy)]
pub struct ConnectInfo(pub SocketAddr);

/// The maximum size of request bodies buffered by extractors.
#[derive(Debug, Clone, Copy)]
pub struct BodyLimit(pub usize);

/// Default request body limit: 2 MiB.
pub const DEFAULT_BODY_LIMIT: usize = 2 * 1024 * 1024;

/// The effective body limit: a per-request [`BodyLimit`] override, the app's
/// limit, or [`DEFAULT_BODY_LIMIT`].
pub fn body_limit_of(ext: &http::Extensions) -> usize {
    ext.get::<BodyLimit>()
        .map(|l| l.0)
        .or_else(|| crate::extract::app_context(ext).map(|c| c.body_limit))
        .unwrap_or(DEFAULT_BODY_LIMIT)
}

/// Convenience accessors on [`Request`].
pub trait RequestExt {
    /// A path parameter by name.
    fn param(&self, name: &str) -> Option<&str>;
    /// A header value as a string.
    fn header(&self, name: &str) -> Option<&str>;
    /// The client IP address, if known.
    fn client_ip(&self) -> Option<std::net::IpAddr>;
    /// Whether the client prefers an HTML response (`Accept: text/html`).
    fn wants_html(&self) -> bool;
}

impl<B> RequestExt for Request<B> {
    fn param(&self, name: &str) -> Option<&str> {
        self.extensions().get::<PathParams>().and_then(|p| p.get(name))
    }
    fn header(&self, name: &str) -> Option<&str> {
        self.headers().get(name).and_then(|v| v.to_str().ok())
    }
    fn client_ip(&self) -> Option<std::net::IpAddr> {
        self.extensions().get::<ConnectInfo>().map(|c| c.0.ip())
    }
    fn wants_html(&self) -> bool {
        self.header("accept").map(|a| a.contains("text/html")).unwrap_or(false)
    }
}
