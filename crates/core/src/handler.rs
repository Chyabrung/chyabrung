//! The [`Handler`] trait: async functions whose arguments are extractors.

use crate::extract::{FromRequest, FromRequestParts};
use crate::request::Request;
use crate::response::{IntoResponse, Response};
use futures_util::future::BoxFuture;
use std::future::Future;
use std::sync::Arc;

/// A type-erased endpoint: request in, response out.
pub type Endpoint = Arc<dyn Fn(Request) -> BoxFuture<'static, Response> + Send + Sync>;

/// An async function usable as a route handler.
///
/// Implemented for async functions and closures taking up to 12 arguments,
/// where every argument but the last implements
/// [`FromRequestParts`] and the last implements [`FromRequest`], and whose
/// output implements [`IntoResponse`].
///
/// If a handler does not compile, check that:
/// - it is `async`,
/// - all arguments are extractors and only the last one consumes the body,
/// - the return type implements `IntoResponse`,
/// - the future is `Send` (don't hold non-`Send` values across `.await`).
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be used as a route handler",
    label = "this is not a valid handler",
    note = "a handler is an `async fn` whose arguments can all be read from the request",
    note = "the argument that reads the body (an input type like `PostRequest`, `Json<T>`, `Form<T>` or `Multipart`) must be the last one",
    note = "the return type must be something a response can be made from: a model, `Vec<Model>`, `Created<T>`, `NoContent`, `Json<T>`, `Html<T>`, `String`, `StatusCode`, or a `Result` of one"
)]
pub trait Handler<T>: Clone + Send + Sync + 'static {
    /// Call the handler with the request.
    fn call(&self, req: Request) -> BoxFuture<'static, Response>;

    /// API docs for this handler when routed with `method` (`GET`, `POST`, ...).
    /// `#[controller]` methods describe themselves from their signature and
    /// doc comment; plain functions have none.
    fn doc(&self, method: &str) -> Option<crate::openapi::RouteDoc> {
        let _ = method;
        None
    }

    /// The name that `chy diagram routes` shows: `PostController::index`, or
    /// `web::home` for a function in the module `web`. Closures have none.
    fn name(&self) -> Option<String> {
        handler_name(std::any::type_name::<Self>())
    }
}

/// `shop::routes::web::home` → `web::home`.
fn handler_name(full: &str) -> Option<String> {
    let path = full.split('<').next().unwrap_or(full);
    if path.contains('{') || path.contains('(') {
        return None;
    }
    let parts: Vec<&str> = path.split("::").collect();
    Some(parts[parts.len().saturating_sub(2)..].join("::"))
}

/// The `T` of [`Handler`] for `#[controller]` methods (generated code only).
#[doc(hidden)]
#[derive(Debug, Clone, Copy)]
pub struct Documented;

impl<F, Fut, R> Handler<()> for F
where
    F: Fn() -> Fut + Clone + Send + Sync + 'static,
    Fut: Future<Output = R> + Send + 'static,
    R: IntoResponse,
{
    fn call(&self, _req: Request) -> BoxFuture<'static, Response> {
        let fut = (self)();
        Box::pin(async move { fut.await.into_response() })
    }
}

macro_rules! impl_handler {
    ( [$($ty:ident),*], $last:ident ) => {
        #[allow(non_snake_case, unused_mut)]
        impl<F, Fut, R, M, $($ty,)* $last> Handler<(M, $($ty,)* $last,)> for F
        where
            F: Fn($($ty,)* $last) -> Fut + Clone + Send + Sync + 'static,
            Fut: Future<Output = R> + Send + 'static,
            R: IntoResponse,
            M: 'static,
            $( $ty: FromRequestParts + 'static, )*
            $last: FromRequest<M> + 'static,
        {
            fn call(&self, req: Request) -> BoxFuture<'static, Response> {
                let f = self.clone();
                Box::pin(async move {
                    let (mut parts, body) = req.into_parts();
                    $(
                        let $ty = match $ty::from_request_parts(&mut parts).await {
                            Ok(v) => v,
                            Err(e) => return e.into_response(),
                        };
                    )*
                    let req = Request::from_parts(parts, body);
                    let $last = match $last::from_request(req).await {
                        Ok(v) => v,
                        Err(e) => return e.into_response(),
                    };
                    f($($ty,)* $last).await.into_response()
                })
            }
        }
    };
}

impl_handler!([], T1);
impl_handler!([T1], T2);
impl_handler!([T1, T2], T3);
impl_handler!([T1, T2, T3], T4);
impl_handler!([T1, T2, T3, T4], T5);
impl_handler!([T1, T2, T3, T4, T5], T6);
impl_handler!([T1, T2, T3, T4, T5, T6], T7);
impl_handler!([T1, T2, T3, T4, T5, T6, T7], T8);
impl_handler!([T1, T2, T3, T4, T5, T6, T7, T8], T9);
impl_handler!([T1, T2, T3, T4, T5, T6, T7, T8, T9], T10);
impl_handler!([T1, T2, T3, T4, T5, T6, T7, T8, T9, T10], T11);
impl_handler!([T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11], T12);

/// Answers a message as if another service sent it (for tests).
#[doc(hidden)]
#[derive(Clone)]
pub struct MessageTest(pub Arc<dyn Fn(crate::AppService, Request) -> BoxFuture<'static, Response> + Send + Sync>);

/// Turn a handler into a type-erased [`Endpoint`].
pub fn into_endpoint<H: Handler<T>, T: 'static>(handler: H) -> Endpoint {
    Arc::new(move |req| {
        let fut = handler.call(req);
        Box::pin(catch_panic(async move { crate::response::finish(fut.await).await }))
    })
}

/// Run `fut`; a panic in it becomes a `500` instead of a dropped connection.
pub(crate) async fn catch_panic(fut: impl std::future::Future<Output = Response>) -> Response {
    use futures_util::FutureExt;
    match std::panic::AssertUnwindSafe(fut).catch_unwind().await {
        Ok(res) => res,
        Err(panic) => {
            let text = panic.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| panic.downcast_ref::<String>().cloned());
            let text = text.unwrap_or_else(|| "no message".into());
            tracing::error!("a request handler panicked: {text}");
            crate::error::Error::internal(format!("The code answering this request panicked: {text}")).into_response()
        }
    }
}
