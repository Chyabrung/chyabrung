use super::CacheStore;
use chyabrung_core::reexports::http::StatusCode;
use chyabrung_core::{Error, Result};
use std::future::Future;
use std::time::{Duration, Instant};

/// A lock that only one holder has at a time, across every process that
/// shares the cache store. Get one with [`Cache::lock`](super::Cache::lock).
///
/// A lock you take with [`acquire`](Lock::acquire) stays held until you
/// [`release`](Lock::release) it or it expires; dropping the `Lock` doesn't
/// release it. [`get`](Lock::get) and [`block`](Lock::block) release it for
/// you, even when your code fails or the request is cancelled.
#[derive(Debug, Clone)]
pub struct Lock {
    store: CacheStore,
    name: String,
    owner: String,
    ttl: Duration,
}

/// The error inside the `423 Locked` that [`Lock::block`] returns when the
/// lock stays taken:
///
/// ```no_run
/// # use chyabrung_db::cache::{Cache, LockTimeout};
/// # use chyabrung_core::duration::DurationExt;
/// # async fn run() -> chyabrung_core::Result<()> {
/// match Cache::lock("report", 1.minutes())?.block(5.seconds(), || async { Ok(()) }).await {
///     Err(error) if error.is::<LockTimeout>() => { /* busy: try later */ }
///     other => other?,
/// }
/// # Ok(()) }
/// ```
#[derive(Debug, Clone)]
pub struct LockTimeout {
    /// The lock's name.
    pub name: String,
    /// How long it was waited for.
    pub waited: Duration,
}

impl std::fmt::Display for LockTimeout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the lock `{}` is still taken after waiting {:?}", self.name, self.waited)
    }
}

impl std::error::Error for LockTimeout {}

struct ReleaseOnDrop<'a> {
    lock: &'a Lock,
    armed: bool,
}

impl Drop for ReleaseOnDrop<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else { return };
        let lock = self.lock.clone();
        runtime.spawn(async move {
            let _ = lock.release().await;
        });
    }
}

impl Lock {
    pub(super) fn new(store: CacheStore, name: &str, ttl: Duration, owner: String) -> Self {
        Self { store, name: name.to_string(), owner, ttl }
    }

    /// The lock's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The token that identifies this holder. Pass it to a job, which can
    /// then release the lock with [`Cache::restore_lock`](super::Cache::restore_lock).
    pub fn owner(&self) -> &str {
        &self.owner
    }

    /// Take the lock if nobody holds it. Returns whether you got it; if so,
    /// call [`release`](Lock::release) when done.
    pub async fn acquire(&self) -> Result<bool> {
        let ttl = (!self.ttl.is_zero()).then_some(self.ttl);
        self.store.driver.acquire_lock(&self.name, &self.owner, ttl).await
    }

    /// Give the lock back. Returns `false` if you no longer held it (it
    /// expired, or someone else holds it now).
    pub async fn release(&self) -> Result<bool> {
        self.store.driver.release_lock(&self.name, &self.owner).await
    }

    /// Release the lock whoever holds it.
    pub async fn force_release(&self) -> Result<()> {
        self.store.driver.force_release_lock(&self.name).await
    }

    /// Hold the lock for its full lifetime again, from now. Returns `false`
    /// if you no longer held it. A [restored](super::Cache::restore_lock)
    /// lock doesn't know its lifetime: use [`refresh_for`](Lock::refresh_for).
    pub async fn refresh(&self) -> Result<bool> {
        if self.ttl.is_zero() {
            return Err(Error::internal(format!(
                "The lock `{}` was restored, so it doesn't know how long to last: use `refresh_for(duration)`",
                self.name
            )));
        }
        self.refresh_for(self.ttl).await
    }

    /// Hold the lock for `ttl` from now. Returns `false` if you no longer held it.
    pub async fn refresh_for(&self, ttl: Duration) -> Result<bool> {
        self.store.driver.refresh_lock(&self.name, &self.owner, ttl.max(Duration::from_millis(1))).await
    }

    /// Run `work` while holding the lock, then release it. Returns `None`
    /// without running `work` when someone else holds the lock.
    pub async fn get<T, F, Fut>(&self, work: F) -> Result<Option<T>>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        if !self.acquire().await? {
            return Ok(None);
        }
        self.run_held(work).await.map(Some)
    }

    /// Wait up to `wait` for the lock, run `work` while holding it, then
    /// release it. If the lock stays taken, fails with `423 Locked` (a
    /// [`LockTimeout`]).
    pub async fn block<T, F, Fut>(&self, wait: Duration, work: F) -> Result<T>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        let deadline = Instant::now() + wait;
        while !self.acquire().await? {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                let timeout = LockTimeout { name: self.name.clone(), waited: wait };
                let message = format!("The lock `{}` is still taken after waiting {wait:?}; try again shortly", self.name);
                return Err(Error::new(StatusCode::LOCKED, message)
                    .with_code("lock_timeout")
                    .with_source(timeout));
            }
            tokio::time::sleep(left.min(Duration::from_millis(250))).await;
        }
        self.run_held(work).await
    }

    async fn run_held<T, F, Fut>(&self, work: F) -> Result<T>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        let mut guard = ReleaseOnDrop { lock: self, armed: true };
        let out = work().await;
        guard.armed = false;
        // The work is done: its result counts, and the lock ends by itself.
        if let Err(e) = self.release().await {
            tracing::warn!("the lock `{}` could not be released: {}", self.name, e.message());
        }
        out
    }
}
