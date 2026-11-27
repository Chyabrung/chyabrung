//! The [`Job`] trait and the [`Worker`] that runs jobs with retries.

use crate::backend::Envelope;
use crate::{now_ms, Queue};
use chyabrung_core::{Error, Result, StateMap};
use futures_util::future::BoxFuture;
use futures_util::FutureExt;
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::collections::HashMap;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::time::Duration;

/// Context passed to jobs: access to shared state like the database.
#[derive(Clone, Default)]
pub struct JobContext {
    state: Arc<StateMap>,
    /// The attempt number (1-based).
    pub attempt: u32,
    /// The job id.
    pub job_id: String,
}

impl std::fmt::Debug for JobContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JobContext").field("attempt", &self.attempt).field("job_id", &self.job_id).finish()
    }
}

impl JobContext {
    /// Get shared state registered on the worker.
    pub fn state<T: Clone + Send + Sync + 'static>(&self) -> Result<T> {
        self.state.get::<T>().cloned().ok_or_else(|| {
            Error::internal(format!("Worker state `{}` not registered; use Worker::state", std::any::type_name::<T>()))
        })
    }
}

/// A background job.
#[async_trait::async_trait]
pub trait Job: Serialize + DeserializeOwned + Send + Sync + 'static {
    /// Unique job type name.
    const NAME: &'static str;
    /// Maximum attempts before the job is marked failed (default 3).
    fn max_attempts(&self) -> u32 {
        3
    }
    /// Delay before retry number `attempt` (default exponential: 2, 4, 8... seconds, max 1 hour).
    fn backoff(attempt: u32) -> Duration {
        Duration::from_secs(2u64.saturating_pow(attempt.min(12)).min(3600))
    }
    /// Do the work.
    async fn handle(&self, ctx: &JobContext) -> Result<()>;
}

type HandlerFn = Arc<dyn Fn(serde_json::Value, JobContext) -> BoxFuture<'static, Result<()>> + Send + Sync>;

struct Registered {
    handler: HandlerFn,
    backoff: fn(u32) -> Duration,
}

/// Pulls jobs from a queue and runs them.
pub struct Worker {
    queue: Queue,
    queues: Vec<String>,
    handlers: HashMap<String, Registered>,
    state: StateMap,
    concurrency: usize,
    poll: Duration,
}

impl std::fmt::Debug for Worker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Worker").field("queues", &self.queues).field("concurrency", &self.concurrency).finish()
    }
}

impl Worker {
    /// A worker for the queue (and its name).
    pub fn new(queue: Queue) -> Self {
        let name = queue.name.clone();
        Self {
            queue,
            queues: vec![name],
            handlers: HashMap::new(),
            state: StateMap::new(),
            concurrency: 4,
            poll: Duration::from_millis(500),
        }
    }

    /// Register a job type.
    pub fn register<J: Job>(mut self) -> Self {
        let handler: HandlerFn = Arc::new(|payload, ctx| {
            Box::pin(async move {
                let job: J = serde_json::from_value(payload)
                    .map_err(|e| Error::internal(format!("Cannot decode job `{}`: {e}", J::NAME)))?;
                job.handle(&ctx).await
            })
        });
        self.handlers.insert(J::NAME.to_string(), Registered { handler, backoff: J::backoff });
        self
    }

    /// Register shared state available via [`JobContext::state`].
    pub fn state<T: Send + Sync + 'static>(mut self, value: T) -> Self {
        self.state.insert(value);
        self
    }

    /// Also process these queues (in priority order).
    pub fn queues(mut self, names: &[&str]) -> Self {
        self.queues = names.iter().map(|s| s.to_string()).collect();
        self
    }

    /// Number of jobs run in parallel (default 4).
    pub fn concurrency(mut self, n: usize) -> Self {
        self.concurrency = n.max(1);
        self
    }

    /// Poll interval when idle (default 500ms).
    pub fn poll_interval(mut self, d: Duration) -> Self {
        self.poll = d;
        self
    }

    async fn next(&self) -> Result<Option<Envelope>> {
        for q in &self.queues {
            if let Some(j) = self.queue.backend.pop(q).await? {
                return Ok(Some(j));
            }
        }
        Ok(None)
    }

    /// Process one available job. Returns `false` when the queue was empty.
    pub async fn work_once(&self) -> Result<bool> {
        let Some(job) = self.next().await? else { return Ok(false) };
        self.process(job, Arc::new(self.state.clone())).await;
        Ok(true)
    }

    /// Process jobs until the queue is empty (handy in tests and CLI commands).
    pub async fn drain(&self) -> Result<usize> {
        let mut n = 0;
        while self.work_once().await? {
            n += 1;
        }
        Ok(n)
    }

    async fn process(&self, mut job: Envelope, state: Arc<StateMap>) {
        let backend = self.queue.backend.clone();
        let Some(reg) = self.handlers.get(&job.name) else {
            job.last_error = Some(format!("No handler registered for job `{}`", job.name));
            tracing::error!("{}", job.last_error.as_deref().unwrap_or_default());
            let _ = backend.fail(job).await;
            return;
        };
        job.attempts += 1;
        let ctx = JobContext { state, attempt: job.attempts, job_id: job.id.clone() };
        let fut = (reg.handler)(job.payload.clone(), ctx);
        let outcome = AssertUnwindSafe(fut).catch_unwind().await;
        let result = match outcome {
            Ok(r) => r,
            Err(_) => Err(Error::internal("job panicked")),
        };
        match result {
            Ok(()) => {
                tracing::info!(job = %job.name, id = %job.id, attempt = job.attempts, "job completed");
                if let Err(e) = backend.ack(&job).await {
                    tracing::error!("failed to ack job {}: {e}", job.id);
                }
            }
            Err(e) => {
                job.last_error = Some(e.message().to_string());
                if job.attempts < job.max_attempts {
                    let delay = (reg.backoff)(job.attempts);
                    job.available_at = now_ms() + delay.as_millis() as u64;
                    tracing::warn!(job = %job.name, id = %job.id, attempt = job.attempts, "job failed, retrying in {:?}: {}", delay, e.message());
                    let _ = backend.retry(job).await;
                } else {
                    tracing::error!(job = %job.name, id = %job.id, "job failed permanently: {}", e.message());
                    let _ = backend.fail(job).await;
                }
            }
        }
    }

    /// Run until `shutdown` resolves, then finish in-flight jobs.
    pub async fn run_until(self, shutdown: impl Future<Output = ()> + Send) {
        let this = Arc::new(self);
        let sem = Arc::new(tokio::sync::Semaphore::new(this.concurrency));
        let mut shutdown = std::pin::pin!(shutdown);
        tracing::info!(queues = ?this.queues, "🥁 worker started");
        loop {
            let permit = tokio::select! {
                p = sem.clone().acquire_owned() => match p { Ok(p) => p, Err(_) => break },
                _ = &mut shutdown => break,
            };
            let next = tokio::select! {
                n = this.next() => n,
                _ = &mut shutdown => break,
            };
            match next {
                Ok(Some(job)) => {
                    let w = this.clone();
                    let state = Arc::new(w.state.clone());
                    tokio::spawn(async move {
                        w.process(job, state).await;
                        drop(permit);
                    });
                }
                Ok(None) => {
                    drop(permit);
                    tokio::select! {
                        _ = tokio::time::sleep(this.poll) => {},
                        _ = &mut shutdown => break,
                    }
                }
                Err(e) => {
                    drop(permit);
                    tracing::error!("queue error: {e}");
                    tokio::time::sleep(this.poll * 4).await;
                }
            }
        }
        tracing::info!("worker stopping; waiting for running jobs");
        let _ = sem.acquire_many(this.concurrency as u32).await;
    }
}
