//! # chyabrung-jobs
//!
//! Background jobs with retries.
//!
//! ```no_run
//! use chyabrung_jobs::*;
//! use serde::{Serialize, Deserialize};
//!
//! #[derive(Serialize, Deserialize)]
//! struct SendWelcome { user_id: i64 }
//!
//! #[async_trait]
//! impl Job for SendWelcome {
//!     const NAME: &'static str = "send_welcome";
//!     async fn handle(&self, ctx: &JobContext) -> chyabrung_core::Result<()> {
//!         tracing::info!("welcoming user {}", self.user_id);
//!         Ok(())
//!     }
//! }
//!
//! # async fn run() -> chyabrung_core::Result<()> {
//! let queue = Queue::memory();
//! queue.dispatch(SendWelcome { user_id: 1 }).await?;
//! Worker::new(queue).register::<SendWelcome>().run_until(chyabrung_core::shutdown_signal()).await;
//! # Ok(()) }
//! ```

#![warn(missing_docs)]
#![forbid(unsafe_code)]

mod backend;
mod worker;

pub use async_trait::async_trait;
pub use backend::{Envelope, MemoryBackend, QueueBackend};
#[cfg(feature = "database")]
pub use backend::DatabaseBackend;
#[cfg(feature = "redis")]
pub use backend::RedisBackend;
pub use worker::{Job, JobContext, Worker};

use chyabrung_core::duration::Lifetime;
use chyabrung_core::Result;
use std::sync::Arc;
use std::time::Duration;

/// Current time in unix milliseconds.
pub(crate) fn now_ms() -> u64 {
    u64::try_from(chyabrung_core::clock::now_ms()).unwrap_or(0)
}

/// The moment `delay` from now, in unix milliseconds. Stays in the range of a
/// database `BIGINT`, so a very long delay never turns into the past.
pub(crate) fn ms_from_now(delay: Duration) -> u64 {
    let delay = u64::try_from(delay.as_millis()).unwrap_or(u64::MAX);
    now_ms().saturating_add(delay).min(i64::MAX as u64)
}

/// A queue handle used to dispatch jobs. Cheap to clone; register it as app state.
#[derive(Clone)]
pub struct Queue {
    pub(crate) backend: Arc<dyn QueueBackend>,
    pub(crate) name: String,
}

impl std::fmt::Debug for Queue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Queue").field("name", &self.name).finish_non_exhaustive()
    }
}

impl Queue {
    /// A queue over any backend.
    pub fn new(backend: impl QueueBackend + 'static) -> Self {
        Self { backend: Arc::new(backend), name: "default".into() }
    }

    /// An in-process queue (jobs are lost on restart).
    pub fn memory() -> Self {
        Self::new(MemoryBackend::default())
    }

    /// A Redis-backed queue.
    #[cfg(feature = "redis")]
    pub async fn redis(url: &str) -> Result<Self> {
        Ok(Self::new(RedisBackend::connect(url, "chy").await?))
    }

    /// A database-backed queue (creates its tables if needed).
    #[cfg(feature = "database")]
    pub async fn database(db: chyabrung_db::Db) -> Result<Self> {
        Ok(Self::new(DatabaseBackend::new(db).await?))
    }

    /// Use a named queue (e.g. `emails`).
    pub fn on(&self, name: &str) -> Self {
        Self { backend: self.backend.clone(), name: name.into() }
    }

    /// The queue name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Dispatch a job for immediate processing. Returns the job id.
    pub async fn dispatch<J: Job>(&self, job: J) -> Result<String> {
        self.dispatch_later(job, Duration::ZERO).await
    }

    /// Dispatch a job to run later: after a while (`10.minutes()`) or at a
    /// moment (`now().end_of_day()?`).
    pub async fn dispatch_later<J: Job>(&self, job: J, delay: impl Lifetime) -> Result<String> {
        let env = Envelope {
            id: uuid::Uuid::new_v4().to_string(),
            queue: self.name.clone(),
            name: J::NAME.to_string(),
            payload: serde_json::to_value(&job)?,
            attempts: 0,
            max_attempts: job.max_attempts(),
            available_at: ms_from_now(delay.time_left()),
            last_error: None,
            failed_at: None,
            unknown_since: None,
            tenant: chyabrung_core::tenant::current(),
            reserved_at: 0,
        };
        let id = env.id.clone();
        self.backend.push(env).await?;
        Ok(id)
    }

    /// Number of waiting jobs.
    pub async fn size(&self) -> Result<usize> {
        self.backend.size(&self.name).await
    }

    /// Jobs that exhausted their retries (from every queue), oldest first.
    pub async fn failed(&self) -> Result<Vec<Envelope>> {
        self.backend.failed().await
    }

    /// Put a failed job back on its queue, with all its attempts. Returns
    /// `false` if no failed job has this id.
    pub async fn retry_failed(&self, id: &str) -> Result<bool> {
        self.backend.retry_failed(id).await
    }

    /// Put every failed job back on its queue. Returns how many.
    pub async fn retry_all_failed(&self) -> Result<usize> {
        let mut n = 0;
        for job in self.failed().await? {
            n += usize::from(self.retry_failed(&job.id).await?);
        }
        Ok(n)
    }

    /// Delete a failed job. Returns `false` if no failed job has this id.
    pub async fn forget_failed(&self, id: &str) -> Result<bool> {
        self.backend.forget_failed(id).await
    }

    /// Delete every failed job. Returns how many.
    pub async fn flush_failed(&self) -> Result<usize> {
        self.backend.flush_failed().await
    }
}

/// `queue: Queue` in a handler: the one registered with `.state(...)`.
impl chyabrung_core::FromRequestParts for Queue {
    async fn from_request_parts(parts: &mut chyabrung_core::reexports::http::request::Parts) -> chyabrung_core::Result<Self> {
        chyabrung_core::extract::state_from_parts(parts)
    }
}
