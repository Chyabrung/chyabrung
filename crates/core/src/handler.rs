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
pub trait Handler<T>: Clone + Send + Sync + 'static {
    /// Call the handler with the request.
    fn call(&self, req: Request) -> BoxFuture<'static, Response>;
}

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

/// Turn a handler into a type-erased [`Endpoint`].
pub fn into_endpoint<H: Handler<T>, T: 'static>(handler: H) -> Endpoint {
    Arc::new(move |req| handler.call(req))
}
