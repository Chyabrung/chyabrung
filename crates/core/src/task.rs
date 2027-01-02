//! Background tasks that keep the request's context.
//!
//! A task started with `tokio::spawn` loses the app it was started from, so
//! `Post::find`, `Cache::get` and friends can't find the app's database or
//! cache there. [`spawn`] carries them along.

use crate::extract::state::{capture_request, scope_request, RequestScope};
use crate::tenant;
use crate::test_run::TestRun;
use std::future::Future;
use futures_util::future::BoxFuture;
use std::sync::{Arc, Mutex, RwLock};
use tokio::task::JoinHandle;

/// What a task carries over from where it was started: the app handling
/// the request, the request's own values, its tenant and database, and the
/// running test (its clock and fakes).
#[derive(Clone, Default)]
pub struct Context {
    request: Option<RequestScope>,
    tenant: Option<tenant::Current>,
    test: Option<Arc<TestRun>>,
    carriers: Vec<Carrier>,
}

impl std::fmt::Debug for Context {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Context").field("in_request", &self.request.is_some()).finish()
    }
}

impl Context {
    /// The context of the code running now.
    pub fn capture() -> Self {
        let carriers = CARRIERS.read().unwrap_or_else(|e| e.into_inner()).clone();
        Self {
            request: capture_request(),
            tenant: tenant::current(),
            test: TestRun::current(),
            carriers: carriers.into_iter().filter_map(|capture| capture()).collect(),
        }
    }

    /// Run `fut` inside this context.
    pub async fn scope<F>(self, fut: F) -> F::Output
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let Self { request, tenant, test, carriers } = self;
        // Every layer around it would hold a copy on the stack.
        let fut = Box::pin(fut);
        let fut = tenant::scope(tenant, crate::test_run::within(test, carried(carriers, fut)));
        match request {
            Some(r) => scope_request(r, fut).await,
            None => fut.await,
        }
    }
}

async fn carried<F>(carriers: Vec<Carrier>, fut: F) -> F::Output
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    if carriers.is_empty() {
        return fut.await;
    }
    let done = Arc::new(Mutex::new(None));
    let slot = done.clone();
    let run: BoxFuture<'static, ()> = Box::pin(async move {
        let value = fut.await;
        *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(value);
    });
    carriers.iter().fold(run, |run, carrier| carrier(run)).await;
    let value = done.lock().unwrap_or_else(|e| e.into_inner()).take();
    value.expect("a carrier runs the whole task")
}

/// Runs a task inside what an extension of the framework keeps for the current
/// code, such as the database chosen for this request.
#[doc(hidden)]
pub type Carrier = Arc<dyn Fn(BoxFuture<'static, ()>) -> BoxFuture<'static, ()> + Send + Sync>;

type Capture = fn() -> Option<Carrier>;

static CARRIERS: RwLock<Vec<Capture>> = RwLock::new(Vec::new());

/// Add something that background tasks, streams and WebSocket connections keep
/// from the request that started them.
#[doc(hidden)]
pub fn carry(capture: fn() -> Option<Carrier>) {
    CARRIERS.write().unwrap_or_else(|e| e.into_inner()).push(capture);
}

/// Start a background task that keeps the current request's context.
pub fn spawn<F>(fut: F) -> JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    tokio::spawn(Context::capture().scope(fut))
}
