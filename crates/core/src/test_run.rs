//! What belongs to one running `#[chyabrung::test]`: its clock and its fakes.
//! Tests run at the same time in one process, so these can't be global.

use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::SystemTime;

tokio::task_local! {
    static CURRENT: Arc<TestRun>;
}

/// One running test.
#[derive(Default)]
pub struct TestRun {
    frozen: Mutex<Option<SystemTime>>,
    values: Mutex<HashMap<TypeId, Arc<dyn Any + Send + Sync>>>,
}

impl TestRun {
    /// The test this code runs in, if any.
    pub fn current() -> Option<Arc<TestRun>> {
        CURRENT.try_with(Arc::clone).ok()
    }

    /// The moment the clock stands still at, if it was moved or stopped.
    pub(crate) fn frozen_time(&self) -> Option<SystemTime> {
        *self.frozen.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn freeze(&self, at: Option<SystemTime>) {
        *self.frozen.lock().unwrap_or_else(|e| e.into_inner()) = at;
    }

    fn values(&self) -> MutexGuard<'_, HashMap<TypeId, Arc<dyn Any + Send + Sync>>> {
        self.values.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Keep a value for the rest of the test.
    pub fn set<T: Send + Sync + 'static>(&self, value: Arc<T>) {
        self.values().insert(TypeId::of::<T>(), value);
    }

    /// The value kept with [`set`](TestRun::set).
    pub fn get<T: Send + Sync + 'static>(&self) -> Option<Arc<T>> {
        self.values().get(&TypeId::of::<T>()).cloned()?.downcast().ok()
    }

    /// Forget the kept value, if it is still `value`.
    pub fn unset<T: Send + Sync + 'static>(&self, value: &Arc<T>) {
        if self.get::<T>().is_some_and(|v| Arc::ptr_eq(&v, value)) {
            self.values().remove(&TypeId::of::<T>());
        }
    }
}

/// Run `fut` as a test of its own (what `#[chyabrung::test]` does).
pub async fn scope<F: Future>(fut: F) -> F::Output {
    CURRENT.scope(Arc::default(), fut).await
}

pub(crate) async fn within<F: Future>(run: Option<Arc<TestRun>>, fut: F) -> F::Output {
    match run {
        Some(r) => CURRENT.scope(r, fut).await,
        None => fut.await,
    }
}
