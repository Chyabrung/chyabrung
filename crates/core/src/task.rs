//! Background tasks that keep the request's context.
//!
//! A task started with `tokio::spawn` loses the app it was started from, so
//! `Post::find`, `Cache::get` and friends can't find the app's database or
//! cache there. [`spawn`] carries them along.

use crate::extract::state::{capture_request, scope_request, RequestScope};
use crate::test_run::TestRun;
use std::future::Future;
use futures_util::future::BoxFuture;
use std::sync::{Arc, RwLock};
use tokio::task::JoinHandle;

/// What a task carries over from where it was started: the app handling
/// the request, the request's own values, and the running test (its clock
/// and fakes).
#[derive(Clone, Default)]
pub struct Context {
    request: Option<RequestScope>,
    test: Option<Arc<TestRun>>,
}

impl std::fmt::Debug for Context {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Context").field("in_request", &self.request.is_some()).finish()
    }
}

impl Context {
    /// The context of the code running now.
    pub fn capture() -> Self {
        Self { request: capture_request(), test: TestRun::current() }
    }

    /// Run `fut` inside this context.
    pub async fn scope<F: Future>(self, fut: F) -> F::Output {
        let fut = crate::test_run::within(self.test, fut);
        match self.request {
            Some(r) => scope_request(r, fut).await,
            None => fut.await,
        }
    }
}

/// Runs a task inside what an extension of the framework keeps for the current
/// code, such as the database chosen for this request.
#[doc(hidden)]
pub type Carrier = Box<dyn FnOnce(BoxFuture<'static, ()>) -> BoxFuture<'static, ()> + Send>;

type Capture = fn() -> Option<Carrier>;

static CARRIERS: RwLock<Vec<Capture>> = RwLock::new(Vec::new());

/// Add something that WebSocket connections keep from the request that opened them.
#[doc(hidden)]
pub fn carry(capture: fn() -> Option<Carrier>) {
    CARRIERS.write().unwrap_or_else(|e| e.into_inner()).push(capture);
}

/// [`spawn`], also with what [`carry`] added.
#[doc(hidden)]
pub fn spawn_carried(fut: impl Future<Output = ()> + Send + 'static) {
    let carriers = CARRIERS.read().unwrap_or_else(|e| e.into_inner()).clone();
    let fut: BoxFuture<'static, ()> = Box::pin(fut);
    spawn(carriers.into_iter().filter_map(|capture| capture()).fold(fut, |fut, carrier| carrier(fut)));
}

/// Start a background task that keeps the current request's context.
pub fn spawn<F>(fut: F) -> JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    tokio::spawn(Context::capture().scope(fut))
}
