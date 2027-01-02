//! The [`Job`] trait and the [`Worker`] that runs jobs with retries.

use crate::backend::{Envelope, QueueBackend};
use crate::{ms_from_now, now_ms, Queue};
use chyabrung_core::rate_limit::TooManyAttempts;
use chyabrung_core::tenant::{self, Current, Enter};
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
    /// Do the work. A rate limit that is reached (`rate_limit::attempt(..).await??`)
    /// puts the job back until it may run, without counting the attempt.
    async fn handle(&self, ctx: &JobContext) -> Result<()>;
}

/// How long a job of an unknown type waits before it is tried again.
const RETRY_UNKNOWN: Duration = Duration::from_secs(30);
/// After this time, a job no worker knows goes to the failed jobs.
const KEEP_UNKNOWN: Duration = Duration::from_secs(24 * 60 * 60);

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
    recover_after: Duration,
    tenants: Option<Arc<dyn Enter>>,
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
            recover_after: Duration::from_secs(120),
            tenants: None,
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

    /// Where the tenants of a multi-tenant app are. A job runs for the tenant
    /// that sent it; when tenants have databases of their own, the worker needs
    /// this to open them: `.tenants(Tenants::new(resolver).databases(dbs))`.
    pub fn tenants(mut self, tenants: impl Enter + 'static) -> Self {
        self.tenants = Some(Arc::new(tenants));
        self
    }

    async fn run(&self, tenant: Option<&Current>, job: BoxFuture<'static, Result<()>>) -> Result<()> {
        match (tenant, &self.tenants) {
            (None, _) => job.await,
            (Some(tenant), Some(tenants)) => tenants.enter(tenant, job).await,
            (Some(tenant), None) if tenant.own_database => Err(Error::internal(format!(
                "The tenant `{}` has its own database: add `.tenants(Tenants::new(resolver).databases(dbs))` to the worker",
                tenant.slug
            ))),
            (Some(tenant), None) => tenant::scope(Some(tenant.clone()), job).await,
        }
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

    /// How long after a worker crashes its jobs are given to another worker
    /// (default 2 minutes). Jobs may run longer than this: a running job is
    /// renewed four times in this period. Use the same value on every worker.
    pub fn recover_after(mut self, d: Duration) -> Self {
        self.recover_after = d;
        self
    }

    async fn next(&self) -> Result<Option<Envelope>> {
        for q in &self.queues {
            if let Some(j) = self.queue.backend.pop(q, self.recover_after).await? {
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
            return wait_for_handler(&*backend, job).await;
        };
        job.unknown_since = None;
        if job.attempts > job.max_attempts {
            return give_up(&*backend, job, "The worker stopped before the job finished").await;
        }
        let ctx = JobContext { state, attempt: job.attempts, job_id: job.id.clone() };
        let fut = (reg.handler)(job.payload.clone(), ctx);
        let reservation = Reservation::keep(backend.clone(), job.clone(), self.recover_after / 4);
        let outcome = AssertUnwindSafe(self.run(job.tenant.as_ref(), fut)).catch_unwind().await;
        job.reserved_at = reservation.stop().await.unwrap_or(job.reserved_at);
        let result = match outcome {
            Ok(r) => r,
            Err(panic) => Err(Error::internal(format!("The job panicked: {}", panic_message(&*panic)))),
        };
        match result {
            Ok(()) => {
                tracing::info!(job = %job.name, id = %job.id, attempt = job.attempts, "job completed");
                if let Err(e) = backend.ack(&job).await {
                    tracing::error!("failed to ack job {}: {e}", job.id);
                }
            }
            Err(e) => {
                if let Some(limited) = e.downcast_ref::<TooManyAttempts>() {
                    // Waiting for a rate limit is not a failed attempt.
                    let delay = limited.retry_after();
                    job.attempts = job.attempts.saturating_sub(1);
                    job.available_at = ms_from_now(delay);
                    tracing::debug!(job = %job.name, id = %job.id, "job waits {delay:?} for its rate limit");
                    if let Err(e) = backend.release(job).await {
                        tracing::error!("failed to requeue a job: {e}");
                    }
                } else if job.attempts < job.max_attempts {
                    job.last_error = Some(e.message().to_string());
                    let delay = (reg.backoff)(job.attempts);
                    job.available_at = ms_from_now(delay);
                    tracing::warn!(job = %job.name, id = %job.id, attempt = job.attempts, "job failed, retrying in {:?}: {}", delay, e.message());
                    let id = job.id.clone();
                    if let Err(e) = backend.release(job).await {
                        tracing::error!("failed to requeue job {id}: {e}");
                    }
                } else {
                    give_up(&*backend, job, e.message()).await;
                }
            }
        }
    }

    /// Run until `shutdown` resolves, then finish in-flight jobs.
    pub async fn run_until(self, shutdown: impl Future<Output = ()> + Send) {
        let this = Arc::new(self);
        let sem = Arc::new(tokio::sync::Semaphore::new(this.concurrency));
        let mut shutdown = std::pin::pin!(shutdown);
        tracing::info!(queues = ?this.queues, "▐╳╳▌ worker started");
        loop {
            let permit = tokio::select! {
                p = sem.clone().acquire_owned() => match p { Ok(p) => p, Err(_) => break },
                _ = &mut shutdown => break,
            };
            // Never stop halfway: a job that was just taken would be lost
            // until its reservation ends.
            let mut stopping = false;
            let next = {
                let mut next = std::pin::pin!(this.next());
                tokio::select! {
                    n = &mut next => n,
                    _ = &mut shutdown => {
                        stopping = true;
                        next.await
                    }
                }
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
                Ok(None) if stopping => drop(permit),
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
                    tokio::select! {
                        _ = tokio::time::sleep(this.poll * 4) => {},
                        _ = &mut shutdown => break,
                    }
                }
            }
            if stopping {
                break;
            }
        }
        tracing::info!("worker stopping; waiting for running jobs");
        let _ = sem.acquire_many(this.concurrency as u32).await;
    }
}

/// Move a job to the failed list.
/// During a deploy, a new job can reach a worker that still runs the old code.
/// It waits for a worker that knows it, and this is not a failed attempt.
async fn wait_for_handler(backend: &dyn QueueBackend, mut job: Envelope) {
    let since = *job.unknown_since.get_or_insert_with(now_ms);
    if now_ms().saturating_sub(since) >= KEEP_UNKNOWN.as_millis() as u64 {
        let message = format!("No worker knows the job `{}`: add `.register::<..>()` for it", job.name);
        return give_up(backend, job, &message).await;
    }
    tracing::warn!(job = %job.name, id = %job.id, "this worker does not know the job, so it goes back to the queue: add `.register::<..>()` for it");
    job.attempts = job.attempts.saturating_sub(1);
    job.available_at = ms_from_now(RETRY_UNKNOWN);
    if let Err(e) = backend.release(job).await {
        tracing::error!("failed to requeue a job: {e}");
    }
}

fn panic_message(panic: &(dyn std::any::Any + Send)) -> &str {
    let text = panic.downcast_ref::<&str>().copied();
    text.or_else(|| panic.downcast_ref::<String>().map(String::as_str)).unwrap_or("no message")
}

async fn give_up(backend: &dyn QueueBackend, mut job: Envelope, message: &str) {
    tracing::error!(job = %job.name, id = %job.id, "job failed permanently: {message}");
    job.last_error = Some(message.to_string());
    job.failed_at = Some(now_ms());
    let id = job.id.clone();
    if let Err(e) = backend.fail(job).await {
        tracing::error!("failed to store failed job {id}: {e}");
    }
}

/// Keeps a job reserved while it runs, from a task of its own so that a busy
/// job doesn't hold it up. Dropping it ends the renewals.
struct Reservation {
    stop: tokio::sync::oneshot::Sender<()>,
    task: tokio::task::JoinHandle<u64>,
}

impl Reservation {
    fn keep(backend: Arc<dyn QueueBackend>, mut job: Envelope, every: Duration) -> Self {
        let (stop, mut stopped) = tokio::sync::oneshot::channel();
        let every = every.max(Duration::from_millis(1));
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut stopped => break,
                    _ = tokio::time::sleep(every) => {},
                }
                match backend.extend(&mut job).await {
                    Ok(true) => {}
                    Ok(false) => {
                        tracing::warn!(job = %job.name, id = %job.id, "another worker took over this job while it was running");
                        break;
                    }
                    Err(e) => tracing::warn!(job = %job.name, id = %job.id, "could not renew the job's reservation: {e}"),
                }
            }
            job.reserved_at
        });
        Self { stop, task }
    }

    /// Stop renewing and return the last `reserved_at`.
    async fn stop(self) -> Option<u64> {
        let _ = self.stop.send(());
        self.task.await.ok()
    }
}
