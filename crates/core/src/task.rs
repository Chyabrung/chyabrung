//! Background tasks that keep the request's context.
//!
//! A task started with `tokio::spawn` loses the app it was started from, so
//! `Post::find`, `Cache::get` and friends can't find the app's database or
//! cache there. [`spawn`] carries them along.

use crate::extract::state::{capture_request, scope_request, RequestScope};
use std::future::Future;
use std::sync::atomic::AtomicI64;
use std::sync::Arc;
use tokio::task::JoinHandle;

/// What a task carries over from where it was started: the app handling
/// the request, the request's own values, and the test clock.
#[derive(Clone, Default)]
pub struct Context {
    request: Option<RequestScope>,
    clock: Option<Arc<AtomicI64>>,
}

impl std::fmt::Debug for Context {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Context").field("in_request", &self.request.is_some()).finish()
    }
}

impl Context {
    /// The context of the code running now.
    pub fn capture() -> Self {
        Self { request: capture_request(), clock: crate::clock::capture() }
    }

    /// Run `fut` inside this context.
    pub async fn scope<F: Future>(self, fut: F) -> F::Output {
        let fut = crate::clock::scope(self.clock, fut);
        match self.request {
            Some(r) => scope_request(r, fut).await,
            None => fut.await,
        }
    }
}

/// Start a background task that keeps the current request's context.
pub fn spawn<F>(fut: F) -> JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    tokio::spawn(Context::capture().scope(fut))
}
