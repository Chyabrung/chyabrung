//! Extractors: typed access to parts of the request.
//!
//! Handler arguments implement [`FromRequestParts`] (headers, path, query,
//! state...) or, for the last argument only, [`FromRequest`] (which may
//! consume the body, like [`Json`](crate::Json) or [`Form`]).
//!
//! ```
//! # use chyabrung_core::prelude::*;
//! # #[derive(serde::Deserialize)] struct Filter { page: Option<u32> }
//! async fn handler(Path(id): Path<i64>, Query(f): Query<Filter>) -> String {
//!     format!("user {id}, page {:?}", f.page)
//! }
//! ```

mod body_extractors;
mod cookies;
pub(crate) mod fields;
mod multipart;
mod path;
pub(crate) mod state;
mod upload;

pub use body_extractors::{Form, Query, RawQuery};
pub use cookies::{Cookie, Cookies, SameSite};
pub use multipart::{Field, Multipart};
pub use path::{deserialize_params, Path};
pub(crate) use body_extractors::read_urlencoded_body;
pub(crate) use upload::read_form;
pub use upload::UploadedFile;
pub(crate) use state::with_app_context;
pub use state::{app_context, current_state, query_without, request_local, state_from_parts, AppContext, Extension, State, StateMap};

use crate::body::Body;
use crate::error::{Error, Result};
use crate::request::{ConnectInfo, Request};
use bytes::Bytes;
use http::request::Parts;
use http::{HeaderMap, Method, Uri};
use std::future::Future;

mod private {
    /// Marker: extractor implemented via `FromRequestParts`.
    #[derive(Debug, Clone, Copy)]
    pub enum ViaParts {}
    /// Marker: extractor implemented via `FromRequest`.
    #[derive(Debug, Clone, Copy)]
    pub enum ViaRequest {}
}
pub use private::{ViaParts, ViaRequest};

/// Extract a value from the request head (everything except the body).
pub trait FromRequestParts: Sized + Send {
    /// Perform the extraction.
    fn from_request_parts(parts: &mut Parts) -> impl Future<Output = Result<Self>> + Send;
}

/// Extract a value from the whole request, possibly consuming the body.
///
/// The `M` parameter is a marker that lets every [`FromRequestParts`] type
/// also be used as the last argument of a handler.
pub trait FromRequest<M = ViaRequest>: Sized + Send {
    /// Perform the extraction.
    fn from_request(req: Request) -> impl Future<Output = Result<Self>> + Send;
}

impl<T: FromRequestParts> FromRequest<ViaParts> for T {
    async fn from_request(req: Request) -> Result<Self> {
        let (mut parts, _) = req.into_parts();
        T::from_request_parts(&mut parts).await
    }
}

impl FromRequest for Request {
    async fn from_request(req: Request) -> Result<Self> {
        Ok(req)
    }
}

impl FromRequest for Body {
    async fn from_request(req: Request) -> Result<Self> {
        Ok(req.into_body())
    }
}

pub(crate) fn body_limit(req: &Request) -> usize {
    crate::request::body_limit_of(req.extensions())
}

pub(crate) async fn read_body(req: Request) -> Result<Bytes> {
    let limit = body_limit(&req);
    read_limited(req.into_body(), limit).await
}

/// The whole body, or what is wrong with it: too large, or it stopped coming.
#[doc(hidden)]
pub async fn read_limited(body: Body, limit: usize) -> Result<Bytes> {
    body.to_bytes_limited(limit).await.map_err(|e| {
        if e.downcast_ref::<http_body_util::LengthLimitError>().is_some() {
            Error::new(
                http::StatusCode::PAYLOAD_TOO_LARGE,
                format!("Request body exceeds the limit of {limit} bytes"),
            )
        } else {
            unreadable_body(&e)
        }
    })
}

/// What to answer when the client's body stopped arriving.
#[doc(hidden)]
pub fn unreadable_body(e: &crate::body::BoxError) -> Error {
    if e.is::<crate::body::StalledBody>() {
        Error::new(http::StatusCode::REQUEST_TIMEOUT, e.to_string())
    } else {
        Error::bad_request(format!("Failed to read request body: {e}"))
    }
}

impl FromRequest for Bytes {
    async fn from_request(req: Request) -> Result<Self> {
        read_body(req).await
    }
}

impl FromRequest for String {
    async fn from_request(req: Request) -> Result<Self> {
        let bytes = read_body(req).await?;
        String::from_utf8(bytes.to_vec())
            .map_err(|_| Error::bad_request("Request body is not valid UTF-8"))
    }
}

impl FromRequestParts for Method {
    async fn from_request_parts(parts: &mut Parts) -> Result<Self> {
        Ok(parts.method.clone())
    }
}

impl FromRequestParts for Uri {
    async fn from_request_parts(parts: &mut Parts) -> Result<Self> {
        Ok(parts.uri.clone())
    }
}

impl FromRequestParts for HeaderMap {
    async fn from_request_parts(parts: &mut Parts) -> Result<Self> {
        Ok(parts.headers.clone())
    }
}

/// All request headers.
///
/// ```
/// # use chyabrung_core::prelude::*;
/// async fn ua(headers: Headers) -> String {
///     headers.get("user-agent").unwrap_or("unknown").to_string()
/// }
/// ```
#[derive(Debug, Clone)]
pub struct Headers(pub HeaderMap);

impl Headers {
    /// Get a header as a string, if present and valid UTF-8.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0.get(name).and_then(|v| v.to_str().ok())
    }
    /// Whether a header is present.
    pub fn contains(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }
}

impl FromRequestParts for Headers {
    async fn from_request_parts(parts: &mut Parts) -> Result<Self> {
        Ok(Headers(parts.headers.clone()))
    }
}

impl FromRequestParts for ConnectInfo {
    async fn from_request_parts(parts: &mut Parts) -> Result<Self> {
        parts
            .extensions
            .get::<ConnectInfo>()
            .copied()
            .ok_or_else(|| Error::internal("ConnectInfo is unavailable for this request"))
    }
}

impl FromRequestParts for crate::request::MatchedPath {
    async fn from_request_parts(parts: &mut Parts) -> Result<Self> {
        parts
            .extensions
            .get::<crate::request::MatchedPath>()
            .cloned()
            .ok_or_else(|| Error::internal("No matched path for this request"))
    }
}

impl<T: FromRequestParts> FromRequestParts for Option<T> {
    async fn from_request_parts(parts: &mut Parts) -> Result<Self> {
        Ok(T::from_request_parts(parts).await.ok())
    }
}

impl<T: FromRequestParts> FromRequestParts for Result<T> {
    async fn from_request_parts(parts: &mut Parts) -> Result<Self> {
        Ok(T::from_request_parts(parts).await)
    }
}
