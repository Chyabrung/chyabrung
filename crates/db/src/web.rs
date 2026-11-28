//! Using the database from handlers: `db: Db` and `cache: Cache` arguments,
//! models taken straight from the URL (`post: Post`), and `Page<T>` responses.

use crate::cache::Cache;
use crate::db::Db;
use crate::query::Page;
use chyabrung_core::reexports::http::request::Parts;
use chyabrung_core::{Error, FromRequestParts, IntoResponse, Json, PathParams, Response, Result};
use serde::Serialize;

/// `db: Db` in a handler: the database registered with `.state(db)`.
impl FromRequestParts for Db {
    async fn from_request_parts(parts: &mut Parts) -> Result<Self> {
        match chyabrung_core::extract::app_context(&parts.extensions).and_then(|c| c.state().get::<Db>()) {
            Some(db) => Ok(db.clone()),
            None => Db::current(),
        }
    }
}

/// `cache: Cache` in a handler: the cache registered with `.state(cache)`.
impl FromRequestParts for Cache {
    async fn from_request_parts(parts: &mut Parts) -> Result<Self> {
        chyabrung_core::extract::app_context(&parts.extensions)
            .and_then(|c| c.state().get::<Cache>())
            .cloned()
            .ok_or_else(|| Error::internal("No cache: add `.state(cache)` to your app (for example `Cache::memory()`)"))
    }
}

/// A page of results answers as JSON.
impl<T: Serialize> IntoResponse for Page<T> {
    fn into_response(self) -> Response {
        Json(self).into_response()
    }
}

/// The URL value that identifies a model in route model binding: the
/// `{post}` parameter for a `Post` (its name in snake case), else `{id}`.
/// Used by the code `#[derive(Model)]` generates.
#[doc(hidden)]
pub fn route_key<'a>(parts: &'a Parts, name: &str) -> Result<&'a str> {
    let params = parts.extensions.get::<PathParams>().map(|p| p.0.as_slice()).unwrap_or(&[]);
    params
        .iter()
        .find(|(k, _)| k == name)
        .or_else(|| params.iter().find(|(k, _)| k == "id"))
        .map(|(_, v)| v.as_str())
        .ok_or_else(|| {
            Error::internal(format!(
                "this route has no `{{{name}}}` or `{{id}}` parameter to find the {name} by; add one to the path (e.g. `/posts/{{id}}`)"
            ))
        })
}

/// The `404` for a URL value that can't be a key (e.g. `abc` for a number).
#[doc(hidden)]
pub fn not_found(table: &str, raw: &str) -> Error {
    Error::not_found(format!("{} {raw} not found", crate::model::singular(table)))
}
