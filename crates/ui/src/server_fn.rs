//! Server functions: async functions marked `#[server]` that run on the
//! server and are called over HTTP (`POST /_chy/fn/<name>`) from the browser.
//!
//! ```ignore
//! #[server]
//! pub async fn add_todo(title: String) -> Result<Todo, ServerFnError> {
//!     let db: Db = server_fn::state()?;
//!     let id = db.table("todos").insert_get_id(&json!({ "title": title })).await?;
//!     Ok(db.table("todos").find(id).await?)
//! }
//! ```
//!
//! Inside a server function, [`state`], [`extract`] and [`context`] give
//! access to app state (e.g. the database) and the current request.

pub use crate::errors::ServerFnError;

#[cfg(not(target_arch = "wasm32"))]
pub use host::*;

#[cfg(not(target_arch = "wasm32"))]
mod host {
    use super::ServerFnError;
    use crate::pages::PageContext;
    use bytes::Bytes;
    use chyabrung_core::handler::Endpoint;
    use chyabrung_core::{Error, FromRequestParts, IntoResponse, PathParams, Request, Result};
    use http::{header, HeaderValue, StatusCode};
    use serde::de::DeserializeOwned;
    use serde::Serialize;
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::Arc;

    /// The future returned by generated server function handlers.
    pub type HandlerFuture = Pin<Box<dyn Future<Output = Result<Vec<u8>>> + Send>>;

    /// A registered server function (collected with `inventory`).
    #[derive(Debug)]
    pub struct ServerFnEntry {
        /// Function name (URL segment).
        pub name: &'static str,
        /// Handler: JSON args in, JSON result out.
        pub handler: fn(Bytes) -> HandlerFuture,
    }

    impl ServerFnEntry {
        /// Create an entry (used by the `#[server]` macro).
        pub const fn new(name: &'static str, handler: fn(Bytes) -> HandlerFuture) -> Self {
            Self { name, handler }
        }
    }

    inventory::collect!(ServerFnEntry);

    type HandlerMap = std::collections::HashMap<&'static str, fn(Bytes) -> HandlerFuture>;

    /// Names of all registered server functions.
    pub fn registered() -> Vec<&'static str> {
        inventory::iter::<ServerFnEntry>.into_iter().map(|e| e.name).collect()
    }

    /// Errors convertible into an HTTP error for server functions.
    pub trait IntoServerError {
        /// Convert.
        fn into_server_error(self) -> Error;
    }
    impl IntoServerError for Error {
        fn into_server_error(self) -> Error {
            self
        }
    }
    impl IntoServerError for ServerFnError {
        fn into_server_error(self) -> Error {
            Error::new(StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR), self.message)
        }
    }

    /// Decode JSON arguments (an empty body means no arguments).
    pub fn decode_args<A: DeserializeOwned>(body: &[u8]) -> Result<A> {
        let body: &[u8] = if body.iter().all(u8::is_ascii_whitespace) { b"{}" } else { body };
        serde_json::from_slice(body).map_err(|e| Error::bad_request(format!("Invalid server function arguments: {e}")))
    }

    /// Encode a server function result.
    pub fn encode_result<T: Serialize, E: IntoServerError>(r: std::result::Result<T, E>) -> Result<Vec<u8>> {
        match r {
            Ok(v) => Ok(serde_json::to_vec(&v)?),
            Err(e) => Err(e.into_server_error()),
        }
    }

    tokio::task_local! {
        static CONTEXT: PageContext;
    }

    /// The current request context (only inside server functions).
    pub fn context() -> Result<PageContext> {
        CONTEXT
            .try_with(Clone::clone)
            .map_err(|_| Error::internal("server_fn::context() called outside of a server function"))
    }

    /// App state registered with `App::state` (only inside server functions).
    pub fn state<T: Clone + Send + Sync + 'static>() -> Result<T> {
        context()?.state::<T>()
    }

    /// Run any extractor (e.g. `Auth`, `Session`) inside a server function.
    pub async fn extract<T: FromRequestParts>() -> Result<T> {
        context()?.extract::<T>().await
    }

    /// The `/_chy/fn/{name}` endpoint.
    pub(crate) fn endpoint() -> Endpoint {
        let map: Arc<HandlerMap> = {
            let mut m = std::collections::HashMap::new();
            for e in inventory::iter::<ServerFnEntry> {
                if m.insert(e.name, e.handler).is_some() {
                    tracing::error!("duplicate server function name `{}`; use #[server(name = \"...\")]", e.name);
                }
            }
            Arc::new(m)
        };
        Arc::new(move |req: Request| {
            let map = map.clone();
            Box::pin(async move {
                let name = req
                    .extensions()
                    .get::<PathParams>()
                    .and_then(|p| p.get("name"))
                    .unwrap_or_default()
                    .to_string();
                let Some(handler) = map.get(name.as_str()).copied() else {
                    return Error::not_found(format!("Unknown server function `{name}`")).into_response();
                };
                // Only accept JSON: browsers send cross-site `text/plain` or form
                // POSTs without a CORS preflight, so requiring JSON stops other
                // sites from calling server functions with the user's cookies.
                let is_json = req
                    .headers()
                    .get(header::CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.split(';').next())
                    .map(|v| v.trim().eq_ignore_ascii_case("application/json"))
                    .unwrap_or(false);
                if !is_json {
                    return Error::new(
                        StatusCode::UNSUPPORTED_MEDIA_TYPE,
                        "Server functions must be called with Content-Type: application/json",
                    )
                    .with_code("unsupported_media_type")
                    .into_response();
                }
                let (parts, body) = req.into_parts();
                let limit = chyabrung_core::request::body_limit_of(&parts.extensions);
                let bytes = match body.to_bytes_limited(limit).await {
                    Ok(b) => b,
                    Err(e) => return Error::bad_request(format!("Could not read body: {e}")).into_response(),
                };
                let cx = PageContext::from_parts(parts);
                match CONTEXT.scope(cx, handler(bytes)).await {
                    Ok(json) => {
                        let mut res = chyabrung_core::Response::new(chyabrung_core::Body::from(json));
                        res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
                        res
                    }
                    Err(e) => e.into_response(),
                }
            })
        })
    }
}

#[cfg(target_arch = "wasm32")]
pub use crate::client::call;
