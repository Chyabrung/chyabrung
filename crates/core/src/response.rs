//! Response types and the [`IntoResponse`] conversion trait.

use crate::body::Body;
use crate::error::Error;
use bytes::Bytes;
use http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode};
use serde::Serialize;
use std::borrow::Cow;

/// An HTTP response with a Chyabrung [`Body`].
pub type Response<B = Body> = http::Response<B>;

/// Anything that can be turned into an HTTP [`Response`].
///
/// Implemented for `&'static str`, `String`, [`Json`], [`Html`],
/// [`StatusCode`], [`Redirect`], [`Error`], `Result<T, E>`, `()` and
/// tuples like `(StatusCode, T)` or `(StatusCode, [(&str, &str); N], T)`.
pub trait IntoResponse {
    /// Perform the conversion.
    fn into_response(self) -> Response;
}

/// Something that can modify a response: a status, headers or cookies.
///
/// Used in tuple responses: `(StatusCode::CREATED, Json(user))`.
pub trait IntoResponseParts {
    /// Apply to the response.
    fn apply(self, res: &mut Response);
}

fn with_content_type(body: impl Into<Body>, ct: &'static str) -> Response {
    let mut res = Response::new(body.into());
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
    res
}

impl IntoResponse for Response {
    fn into_response(self) -> Response {
        self
    }
}

type Pending = std::sync::Arc<std::sync::Mutex<Option<futures_util::future::BoxFuture<'static, Response>>>>;

#[derive(Clone)]
struct Later(Pending);

/// A response that takes some async work to make, such as opening a file.
/// The router waits for it before middleware sees the response. A status or
/// headers put on the returned response are added to the final one.
pub fn later(fut: impl std::future::Future<Output = Response> + Send + 'static) -> Response {
    let mut res = Response::new(Body::empty());
    res.extensions_mut().insert(Later(std::sync::Arc::new(std::sync::Mutex::new(Some(Box::pin(fut))))));
    res
}

/// Wait for a response made with [`later`]; others are returned as they are.
pub(crate) async fn finish(mut res: Response) -> Response {
    let Some(Later(slot)) = res.extensions_mut().remove::<Later>() else { return res };
    let fut = slot.lock().unwrap_or_else(|e| e.into_inner()).take();
    let Some(fut) = fut else { return res };
    let mut done = fut.await;
    if done.status() == StatusCode::OK {
        *done.status_mut() = res.status();
    }
    let mut last = None;
    for (name, value) in std::mem::take(res.headers_mut()) {
        if let Some(name) = name {
            done.headers_mut().remove(&name);
            last = Some(name);
        }
        if let Some(name) = &last {
            done.headers_mut().append(name.clone(), value);
        }
    }
    done.extensions_mut().extend(std::mem::take(res.extensions_mut()));
    done
}

impl IntoResponse for () {
    fn into_response(self) -> Response {
        Response::new(Body::empty())
    }
}

impl IntoResponse for &'static str {
    fn into_response(self) -> Response {
        with_content_type(self, "text/plain; charset=utf-8")
    }
}

impl IntoResponse for String {
    fn into_response(self) -> Response {
        with_content_type(self, "text/plain; charset=utf-8")
    }
}

impl IntoResponse for Cow<'static, str> {
    fn into_response(self) -> Response {
        with_content_type(self, "text/plain; charset=utf-8")
    }
}

impl IntoResponse for Bytes {
    fn into_response(self) -> Response {
        with_content_type(self, "application/octet-stream")
    }
}

impl IntoResponse for Vec<u8> {
    fn into_response(self) -> Response {
        with_content_type(self, "application/octet-stream")
    }
}

impl IntoResponse for Body {
    fn into_response(self) -> Response {
        Response::new(self)
    }
}

impl IntoResponse for StatusCode {
    fn into_response(self) -> Response {
        let mut res = Response::new(Body::empty());
        *res.status_mut() = self;
        res
    }
}

impl IntoResponse for std::convert::Infallible {
    fn into_response(self) -> Response {
        match self {}
    }
}

impl<T: IntoResponse, E: IntoResponse> IntoResponse for Result<T, E> {
    fn into_response(self) -> Response {
        match self {
            Ok(v) => v.into_response(),
            Err(e) => e.into_response(),
        }
    }
}

impl<T: IntoResponse> IntoResponse for Option<T> {
    /// `None` becomes a 404 JSON error.
    fn into_response(self) -> Response {
        match self {
            Some(v) => v.into_response(),
            None => Error::not_found("Resource not found").into_response(),
        }
    }
}

// ---- response parts ------------------------------------------------------

impl IntoResponseParts for StatusCode {
    fn apply(self, res: &mut Response) {
        *res.status_mut() = self;
    }
}

impl IntoResponseParts for HeaderMap {
    fn apply(self, res: &mut Response) {
        res.headers_mut().extend(self);
    }
}

impl<K: AsRef<str>, V: AsRef<str>, const N: usize> IntoResponseParts for [(K, V); N] {
    fn apply(self, res: &mut Response) {
        for (k, v) in self {
            insert_header(res, k.as_ref(), v.as_ref());
        }
    }
}

impl<K: AsRef<str>, V: AsRef<str>> IntoResponseParts for Vec<(K, V)> {
    fn apply(self, res: &mut Response) {
        for (k, v) in self {
            insert_header(res, k.as_ref(), v.as_ref());
        }
    }
}

fn insert_header(res: &mut Response, k: &str, v: &str) {
    match (HeaderName::from_bytes(k.as_bytes()), HeaderValue::from_str(v)) {
        (Ok(name), Ok(value)) => {
            res.headers_mut().insert(name, value);
        }
        _ => tracing::warn!(header = k, "ignoring invalid response header"),
    }
}

macro_rules! impl_tuple_response {
    ($($p:ident),+) => {
        impl<$($p: IntoResponseParts,)+ R: IntoResponse> IntoResponse for ($($p,)+ R) {
            #[allow(non_snake_case)]
            fn into_response(self) -> Response {
                let ($($p,)+ r) = self;
                let mut res = r.into_response();
                $($p.apply(&mut res);)+
                res
            }
        }
    };
}
impl_tuple_response!(P1);
impl_tuple_response!(P1, P2);
impl_tuple_response!(P1, P2, P3);
impl_tuple_response!(P1, P2, P3, P4);

// ---- Json -----------------------------------------------------------------

/// JSON request body extractor and response type.
///
/// ```
/// # use chyabrung_core::prelude::*;
/// async fn handler() -> Json<serde_json::Value> {
///     Json(serde_json::json!({"ok": true}))
/// }
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Json<T>(pub T);

impl<T> std::ops::Deref for Json<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: Serialize> IntoResponse for Json<T> {
    fn into_response(self) -> Response {
        match serde_json::to_vec(&self.0) {
            Ok(v) => with_content_type(v, "application/json"),
            Err(e) => Error::internal(format!("failed to serialize JSON response: {e}")).into_response(),
        }
    }
}

/// Types that answer as JSON when returned from a handler, alone or in a
/// `Vec`. `#[model]` implements it, so a handler can return `Post`
/// or `Vec<Post>` directly.
pub trait JsonResponse: Serialize {}

impl<T: JsonResponse> IntoResponse for Vec<T> {
    fn into_response(self) -> Response {
        Json(self).into_response()
    }
}

/// `201 Created` with a JSON body: return `Created(post)` after creating something.
///
/// ```
/// # use chyabrung_core::prelude::*;
/// async fn store() -> Created<&'static str> { Created("made") }
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Created<T>(pub T);

impl<T: Serialize> IntoResponse for Created<T> {
    fn into_response(self) -> Response {
        let mut res = Json(self.0).into_response();
        if res.status() == StatusCode::OK {
            *res.status_mut() = StatusCode::CREATED;
        }
        res
    }
}

/// `204 No Content`: return `NoContent` after deleting something.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NoContent;

impl IntoResponse for NoContent {
    fn into_response(self) -> Response {
        StatusCode::NO_CONTENT.into_response()
    }
}

// ---- Html -----------------------------------------------------------------

/// An HTML response.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Html<T>(pub T);

impl<T: Into<Body>> IntoResponse for Html<T> {
    fn into_response(self) -> Response {
        with_content_type(self.0, "text/html; charset=utf-8")
    }
}

// ---- Redirect -------------------------------------------------------------

/// A redirect response.
#[derive(Debug, Clone)]
pub struct Redirect {
    status: StatusCode,
    location: String,
}

impl Redirect {
    /// 303 See Other — the usual redirect after a form POST.
    pub fn to(uri: impl Into<String>) -> Self {
        Self { status: StatusCode::SEE_OTHER, location: uri.into() }
    }
    /// 307 Temporary Redirect (method preserved).
    pub fn temporary(uri: impl Into<String>) -> Self {
        Self { status: StatusCode::TEMPORARY_REDIRECT, location: uri.into() }
    }
    /// 308 Permanent Redirect (method preserved).
    pub fn permanent(uri: impl Into<String>) -> Self {
        Self { status: StatusCode::PERMANENT_REDIRECT, location: uri.into() }
    }
    /// The redirect target.
    pub fn location(&self) -> &str {
        &self.location
    }
}

impl IntoResponse for Redirect {
    fn into_response(self) -> Response {
        match HeaderValue::from_str(&self.location) {
            Ok(v) => {
                let mut res = self.status.into_response();
                res.headers_mut().insert(header::LOCATION, v);
                res
            }
            Err(_) => Error::internal("invalid redirect location").into_response(),
        }
    }
}

/// Builder-style helpers on responses.
pub trait ResponseExt {
    /// Set a header, ignoring invalid values.
    fn with_header(self, name: &str, value: &str) -> Self;
    /// Set the status.
    fn with_status(self, status: StatusCode) -> Self;
}

impl ResponseExt for Response {
    fn with_header(mut self, name: &str, value: &str) -> Self {
        insert_header(&mut self, name, value);
        self
    }
    fn with_status(mut self, status: StatusCode) -> Self {
        *self.status_mut() = status;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tuple_responses() {
        let res = (StatusCode::CREATED, [("x-test", "1")], "ok").into_response();
        assert_eq!(res.status(), StatusCode::CREATED);
        assert_eq!(res.headers()["x-test"], "1");
    }

    #[test]
    fn redirect() {
        let res = Redirect::to("/home").into_response();
        assert_eq!(res.status(), StatusCode::SEE_OTHER);
        assert_eq!(res.headers()[header::LOCATION], "/home");
    }

    #[test]
    fn json_and_html_content_types() {
        let res = Json(serde_json::json!({"a": 1})).into_response();
        assert_eq!(res.headers()[header::CONTENT_TYPE], "application/json");
        let res = Html("<p>x</p>").into_response();
        assert_eq!(res.headers()[header::CONTENT_TYPE], "text/html; charset=utf-8");
    }

    #[test]
    fn option_none_is_404() {
        let res = None::<String>.into_response();
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
    }
}
