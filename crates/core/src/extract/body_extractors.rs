//! Query, Json and Form extractors.

use super::fields::{read_urlencoded, FieldError};
use super::{read_body, FromRequest, FromRequestParts};
use crate::error::{Error, Result};
use crate::form::SubmittedForm;
use crate::request::Request;
use crate::response::Json;
use http::request::Parts;
use http::{header, Method, StatusCode};
use serde::de::DeserializeOwned;

/// Extract typed query string parameters.
///
/// ```
/// # use chyabrung_core::prelude::*;
/// #[derive(serde::Deserialize)]
/// struct Search { q: String, page: Option<u32> }
/// async fn search(Query(s): Query<Search>) -> String { s.q }
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Query<T>(pub T);

impl<T> std::ops::Deref for Query<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: DeserializeOwned + Send> FromRequestParts for Query<T> {
    async fn from_request_parts(parts: &mut Parts) -> Result<Self> {
        let q = parts.uri.query().unwrap_or("");
        read_urlencoded(q.as_bytes())
            .map(Query)
            .map_err(|e| Error::bad_request(format!("Invalid query string: {e}")))
    }
}

/// The raw, undecoded query string.
#[derive(Debug, Clone, Default)]
pub struct RawQuery(pub Option<String>);

impl FromRequestParts for RawQuery {
    async fn from_request_parts(parts: &mut Parts) -> Result<Self> {
        Ok(RawQuery(parts.uri.query().map(str::to_owned)))
    }
}

fn content_type(req: &Request) -> Option<&str> {
    req.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok())
}

fn is_json(ct: &str) -> bool {
    let mime = ct.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    mime == "application/json" || (mime.starts_with("application/") && mime.ends_with("+json"))
}

impl<T: DeserializeOwned + Send> FromRequest for Json<T> {
    async fn from_request(req: Request) -> Result<Self> {
        match content_type(&req) {
            Some(ct) if is_json(ct) => {}
            _ => {
                return Err(Error::new(
                    StatusCode::UNSUPPORTED_MEDIA_TYPE,
                    "Expected request with `Content-Type: application/json`",
                ))
            }
        }
        let bytes = read_body(req).await?;
        parse_json(&bytes).map(Json)
    }
}

/// Parse JSON bytes, mapping syntax errors to 400 and data errors to 422.
pub(crate) fn parse_json<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    serde_json::from_slice(bytes).map_err(|e| match e.classify() {
        serde_json::error::Category::Data => {
            Error::unprocessable(format!("Invalid JSON body: {e}"))
        }
        _ => Error::bad_request(format!("Malformed JSON body: {e}")),
    })
}

/// URL-encoded form extractor (`application/x-www-form-urlencoded`).
///
/// For `GET`/`HEAD` requests it reads the query string instead.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Form<T>(pub T);

impl<T> std::ops::Deref for Form<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: DeserializeOwned + Send> FromRequest for Form<T> {
    async fn from_request(req: Request) -> Result<Self> {
        if req.method() == Method::GET || req.method() == Method::HEAD {
            let q = req.uri().query().unwrap_or("");
            return read_urlencoded(q.as_bytes()).map(Form).map_err(|e| e.into_invalid(|_| None));
        }
        let ok = content_type(&req)
            .map(|ct| ct.starts_with("application/x-www-form-urlencoded"))
            .unwrap_or(false);
        if !ok {
            return Err(Error::new(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "Expected request with `Content-Type: application/x-www-form-urlencoded`",
            ));
        }
        read_urlencoded_body(req).await?.map(Form).map_err(|e| e.into_invalid(|_| None))
    }
}

/// Read a URL-encoded body, remembering what was typed.
pub(crate) async fn read_urlencoded_body<T: DeserializeOwned>(req: Request) -> Result<std::result::Result<T, FieldError>> {
    let submitted = req.extensions().get::<SubmittedForm>().cloned();
    let bytes = read_body(req).await?;
    if let Some(s) = submitted {
        s.remember(&bytes);
    }
    Ok(read_urlencoded(&bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::body::Body;
    use serde::Deserialize;

    #[derive(Deserialize, Debug, PartialEq)]
    struct In {
        name: String,
        age: u32,
    }

    fn req(ct: &str, body: &'static str) -> Request {
        http::Request::builder()
            .method("POST")
            .uri("/?name=q&age=3")
            .header("content-type", ct)
            .body(Body::from(body))
            .unwrap_or_default()
    }

    #[tokio::test]
    async fn json_ok() {
        let r = Json::<In>::from_request(req("application/json", r#"{"name":"a","age":1}"#)).await;
        assert_eq!(r.ok().map(|j| j.0), Some(In { name: "a".into(), age: 1 }));
    }

    #[tokio::test]
    async fn json_wrong_type_is_415() {
        let r = Json::<In>::from_request(req("text/plain", "{}")).await;
        assert_eq!(r.err().map(|e| e.status()), Some(StatusCode::UNSUPPORTED_MEDIA_TYPE));
    }

    #[tokio::test]
    async fn json_bad_data_is_422_and_syntax_400() {
        let r = Json::<In>::from_request(req("application/json", r#"{"name":"a"}"#)).await;
        assert_eq!(r.err().map(|e| e.status()), Some(StatusCode::UNPROCESSABLE_ENTITY));
        let r = Json::<In>::from_request(req("application/json", "{oops")).await;
        assert_eq!(r.err().map(|e| e.status()), Some(StatusCode::BAD_REQUEST));
    }

    #[tokio::test]
    async fn form_ok() {
        let r = Form::<In>::from_request(req("application/x-www-form-urlencoded", "name=bob&age=30")).await;
        assert_eq!(r.ok().map(|j| j.0), Some(In { name: "bob".into(), age: 30 }));
    }

    #[tokio::test]
    async fn query_ok() {
        let (mut parts, _) = req("text/plain", "").into_parts();
        let q = Query::<In>::from_request_parts(&mut parts).await;
        assert_eq!(q.ok().map(|q| q.0), Some(In { name: "q".into(), age: 3 }));
    }
}
