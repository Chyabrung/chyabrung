use chyabrung_core::{Error, Result};
use chyabrung_jobs::*;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Default)]
struct Counter(Arc<AtomicU32>);

#[derive(Serialize, Deserialize)]
struct Add {
    n: u32,
}

#[async_trait]
impl Job for Add {
    const NAME: &'static str = "add";
    async fn handle(&self, ctx: &JobContext) -> Result<()> {
        ctx.state::<Counter>()?.0.fetch_add(self.n, Ordering::SeqCst);
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
struct Flaky;

#[async_trait]
impl Job for Flaky {
    const NAME: &'static str = "flaky";
    fn max_attempts(&self) -> u32 {
        3
    }
    fn backoff(_attempt: u32) -> Duration {
        Duration::ZERO
    }
    async fn handle(&self, ctx: &JobContext) -> Result<()> {
        if ctx.attempt < 2 {
            Err(Error::internal("first attempt fails"))
        } else {
            ctx.state::<Counter>()?.0.fetch_add(100, Ordering::SeqCst);
            Ok(())
        }
    }
}

#[derive(Serialize, Deserialize)]
struct AlwaysFails;

#[async_trait]
impl Job for AlwaysFails {
    const NAME: &'static str = "always_fails";
    fn backoff(_attempt: u32) -> Duration {
        Duration::ZERO
    }
    async fn handle(&self, _ctx: &JobContext) -> Result<()> {
        Err(Error::internal("boom"))
    }
}

async fn exercise(queue: Queue) {
    let counter = Counter::default();
    queue.dispatch(Add { n: 2 }).await.unwrap();
    queue.dispatch(Add { n: 3 }).await.unwrap();
    queue.dispatch(Flaky).await.unwrap();
    queue.dispatch(AlwaysFails).await.unwrap();
    queue.dispatch_later(Add { n: 1000 }, Duration::from_secs(3600)).await.unwrap();
    queue.dispatch_later(Add { n: 1000 }, Duration::MAX).await.unwrap();

    let worker = Worker::new(queue.clone())
        .register::<Add>()
        .register::<Flaky>()
        .register::<AlwaysFails>()
        .state(counter.clone());
    worker.drain().await.unwrap();
    assert_eq!(counter.0.load(Ordering::SeqCst), 105);
    let failed = queue.failed().await.unwrap();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].attempts, 3);
    assert_eq!(failed[0].last_error.as_deref(), Some("boom"));
    assert_eq!(queue.size().await.unwrap(), 2, "delayed jobs still waiting");
}

#[tokio::test]
async fn memory_queue() {
    exercise(Queue::memory()).await;
}

#[tokio::test]
async fn database_queue() {
    let db = chyabrung_db::Db::memory().await.unwrap();
    exercise(Queue::database(db).await.unwrap()).await;
}

#[tokio::test]
async fn worker_runs_until_shutdown() {
    let queue = Queue::memory();
    let counter = Counter::default();
    for _ in 0..10 {
        queue.dispatch(Add { n: 1 }).await.unwrap();
    }
    let worker = Worker::new(queue).register::<Add>().state(counter.clone()).poll_interval(Duration::from_millis(10));
    worker.run_until(tokio::time::sleep(Duration::from_millis(200))).await;
    assert_eq!(counter.0.load(Ordering::SeqCst), 10);
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Panics;

#[async_trait]
impl Job for Panics {
    const NAME: &'static str = "panics";
    fn max_attempts(&self) -> u32 {
        1
    }
    async fn handle(&self, _: &JobContext) -> Result<()> {
        panic!("no paper in printer {}", 7)
    }
}

#[tokio::test]
async fn a_panic_keeps_its_message() {
    let queue = Queue::memory();
    queue.dispatch(Panics).await.unwrap();
    Worker::new(queue.clone()).register::<Panics>().drain().await.unwrap();
    let failed = queue.failed().await.unwrap();
    assert_eq!(failed[0].last_error.as_deref(), Some("The job panicked: no paper in printer 7"));
}

/// The old version of an app must not lose the jobs of the new one.
#[tokio::test]
async fn unknown_jobs_wait_for_a_worker_that_knows_them() {
    let queue = Queue::memory();
    queue.dispatch(Add { n: 3 }).await.unwrap();
    assert_eq!(Worker::new(queue.clone()).drain().await.unwrap(), 1);
    assert!(queue.failed().await.unwrap().is_empty());
    assert_eq!(queue.size().await.unwrap(), 1, "it waits");

    let counter = Counter::default();
    let worker = || Worker::new(queue.clone()).register::<Add>().state(counter.clone());
    assert_eq!(worker().drain().await.unwrap(), 0, "not at once");
}

#[tokio::test]
async fn a_job_no_worker_knows_fails_after_a_day() {
    let backend = Arc::new(MemoryBackend::default());
    let queue = Queue::new(Shared(backend.clone()));
    queue.dispatch(Add { n: 3 }).await.unwrap();
    let mut job = backend.pop("default", LEASE).await.unwrap().unwrap();
    let day = 24 * 60 * 60 * 1000;
    job.unknown_since = Some(chyabrung_core::clock::now_ms() as u64 - day);
    backend.release(job).await.unwrap();
    Worker::new(queue.clone()).drain().await.unwrap();
    assert!(queue.failed().await.unwrap()[0].last_error.as_deref().unwrap().contains("No worker knows the job"));
}

struct DatabaseDown;

fn down() -> Error {
    Error::unavailable("the server is down")
}

#[async_trait]
impl QueueBackend for DatabaseDown {
    async fn push(&self, _: Envelope) -> Result<()> {
        Err(down())
    }
    async fn pop(&self, _: &str, _: Duration) -> Result<Option<Envelope>> {
        Err(down())
    }
    async fn extend(&self, _: &mut Envelope) -> Result<bool> {
        Err(down())
    }
    async fn ack(&self, _: &Envelope) -> Result<()> {
        Err(down())
    }
    async fn release(&self, _: Envelope) -> Result<()> {
        Err(down())
    }
    async fn fail(&self, _: Envelope) -> Result<()> {
        Err(down())
    }
    async fn size(&self, _: &str) -> Result<usize> {
        Err(down())
    }
    async fn failed(&self) -> Result<Vec<Envelope>> {
        Err(down())
    }
    async fn retry_failed(&self, _: &str) -> Result<bool> {
        Err(down())
    }
    async fn forget_failed(&self, _: &str) -> Result<bool> {
        Err(down())
    }
    async fn flush_failed(&self) -> Result<usize> {
        Err(down())
    }
}

#[tokio::test]
async fn a_worker_without_a_queue_stops_at_once() {
    let queue = Queue::new(DatabaseDown);
    let started = std::time::Instant::now();
    let worker = Worker::new(queue).poll_interval(Duration::from_secs(5));
    worker.run_until(tokio::time::sleep(Duration::from_millis(50))).await;
    assert!(started.elapsed() < Duration::from_secs(3));
}

/// Takes a while to hand out a job.
struct SlowToTake(MemoryBackend);

#[async_trait]
impl QueueBackend for SlowToTake {
    async fn push(&self, job: Envelope) -> Result<()> {
        self.0.push(job).await
    }
    async fn pop(&self, queue: &str, lease: Duration) -> Result<Option<Envelope>> {
        let job = self.0.pop(queue, lease).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        job
    }
    async fn extend(&self, job: &mut Envelope) -> Result<bool> {
        self.0.extend(job).await
    }
    async fn ack(&self, job: &Envelope) -> Result<()> {
        self.0.ack(job).await
    }
    async fn release(&self, job: Envelope) -> Result<()> {
        self.0.release(job).await
    }
    async fn fail(&self, job: Envelope) -> Result<()> {
        self.0.fail(job).await
    }
    async fn size(&self, queue: &str) -> Result<usize> {
        self.0.size(queue).await
    }
    async fn failed(&self) -> Result<Vec<Envelope>> {
        self.0.failed().await
    }
    async fn retry_failed(&self, id: &str) -> Result<bool> {
        self.0.retry_failed(id).await
    }
    async fn forget_failed(&self, id: &str) -> Result<bool> {
        self.0.forget_failed(id).await
    }
    async fn flush_failed(&self) -> Result<usize> {
        self.0.flush_failed().await
    }
}

#[tokio::test]
async fn a_job_taken_during_shutdown_still_runs() {
    let queue = Queue::new(SlowToTake(MemoryBackend::default()));
    let counter = Counter::default();
    queue.dispatch(Add { n: 1 }).await.unwrap();
    let worker = Worker::new(queue).register::<Add>().state(counter.clone());
    worker.run_until(tokio::time::sleep(Duration::from_millis(50))).await;
    assert_eq!(counter.0.load(Ordering::SeqCst), 1);
}

const LEASE: Duration = Duration::from_millis(500);

#[derive(Serialize, Deserialize)]
struct Slow;

#[async_trait]
impl Job for Slow {
    const NAME: &'static str = "slow";
    async fn handle(&self, ctx: &JobContext) -> Result<()> {
        tokio::time::sleep(LEASE * 4).await;
        ctx.state::<Counter>()?.0.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
struct OneShot;

#[async_trait]
impl Job for OneShot {
    const NAME: &'static str = "one_shot";
    fn max_attempts(&self) -> u32 {
        1
    }
    async fn handle(&self, _ctx: &JobContext) -> Result<()> {
        Err(Error::internal("boom"))
    }
}

async fn manage_failed(queue: Queue) {
    let worker = Worker::new(queue.clone()).register::<OneShot>();
    let mut ids = vec![];
    for _ in 0..3 {
        ids.push(queue.dispatch(OneShot).await.unwrap());
        worker.drain().await.unwrap();
        tokio::time::sleep(Duration::from_millis(3)).await;
    }
    let failed = queue.failed().await.unwrap();
    assert_eq!(failed.iter().map(|j| &j.id).collect::<Vec<_>>(), ids.iter().collect::<Vec<_>>(), "oldest first");
    assert!(failed[0].failed_at.is_some());

    assert!(!queue.retry_failed("nope").await.unwrap());
    assert!(!queue.forget_failed("nope").await.unwrap());
    assert!(queue.retry_failed(&ids[0]).await.unwrap());
    assert!(!queue.retry_failed(&ids[0]).await.unwrap(), "it left the failed list");
    assert_eq!((queue.failed().await.unwrap().len(), queue.size().await.unwrap()), (2, 1));
    assert_eq!(worker.drain().await.unwrap(), 1, "the retried job runs again");
    let failed = queue.failed().await.unwrap();
    assert_eq!((failed.len(), failed[2].attempts), (3, 1));

    assert!(queue.forget_failed(&ids[1]).await.unwrap());
    assert_eq!(queue.retry_all_failed().await.unwrap(), 2);
    assert_eq!(worker.drain().await.unwrap(), 2);
    assert_eq!(queue.flush_failed().await.unwrap(), 2);
    assert!(queue.failed().await.unwrap().is_empty());
}

/// A job whose worker disappears comes back, and counts the lost attempts.
async fn survives_crashes(backend: impl QueueBackend + 'static) {
    let backend = Arc::new(backend);
    let queue = Queue::new(Shared(backend.clone()));
    let id = queue.dispatch(AlwaysFails).await.unwrap();
    let crashed = backend.pop("default", LEASE).await.unwrap().unwrap();
    assert_eq!((&crashed.id, crashed.attempts), (&id, 1));
    assert!(backend.pop("default", LEASE).await.unwrap().is_none(), "reserved");

    tokio::time::sleep(LEASE * 2).await;
    let mut second = backend.pop("default", LEASE).await.unwrap().unwrap();
    assert_eq!((&second.id, second.attempts), (&id, 2));

    let mut late = crashed.clone();
    assert!(!backend.extend(&mut late).await.unwrap(), "the first worker lost the job");
    backend.ack(&crashed).await.unwrap();
    backend.fail(crashed.clone()).await.unwrap();
    backend.release(crashed).await.unwrap();
    assert!(queue.failed().await.unwrap().is_empty());
    assert!(backend.pop("default", LEASE).await.unwrap().is_none());
    tokio::time::sleep(Duration::from_millis(5)).await;
    assert!(backend.extend(&mut second).await.unwrap(), "the second worker still has it");

    tokio::time::sleep(LEASE * 2).await;
    assert_eq!(backend.pop("default", LEASE).await.unwrap().unwrap().attempts, 3);
    tokio::time::sleep(LEASE * 2).await;
    Worker::new(queue.clone()).register::<AlwaysFails>().recover_after(LEASE).drain().await.unwrap();
    let failed = queue.failed().await.unwrap();
    assert_eq!(failed.len(), 1, "no endless crash loop");
    assert_eq!(failed[0].last_error.as_deref(), Some("The worker stopped before the job finished"));
}

struct Shared<B>(Arc<B>);

#[async_trait]
impl<B: QueueBackend> QueueBackend for Shared<B> {
    async fn push(&self, job: Envelope) -> Result<()> {
        self.0.push(job).await
    }
    async fn pop(&self, queue: &str, lease: Duration) -> Result<Option<Envelope>> {
        self.0.pop(queue, lease).await
    }
    async fn extend(&self, job: &mut Envelope) -> Result<bool> {
        self.0.extend(job).await
    }
    async fn ack(&self, job: &Envelope) -> Result<()> {
        self.0.ack(job).await
    }
    async fn release(&self, job: Envelope) -> Result<()> {
        self.0.release(job).await
    }
    async fn fail(&self, job: Envelope) -> Result<()> {
        self.0.fail(job).await
    }
    async fn size(&self, queue: &str) -> Result<usize> {
        self.0.size(queue).await
    }
    async fn failed(&self) -> Result<Vec<Envelope>> {
        self.0.failed().await
    }
    async fn retry_failed(&self, id: &str) -> Result<bool> {
        self.0.retry_failed(id).await
    }
    async fn forget_failed(&self, id: &str) -> Result<bool> {
        self.0.forget_failed(id).await
    }
    async fn flush_failed(&self) -> Result<usize> {
        self.0.flush_failed().await
    }
}

/// Two workers, and a job that takes longer than `recover_after`.
async fn long_job_runs_once(queue: Queue) {
    let counter = Counter::default();
    queue.dispatch(Slow).await.unwrap();
    let worker = || {
        Worker::new(queue.clone())
            .register::<Slow>()
            .state(counter.clone())
            .recover_after(LEASE)
            .poll_interval(Duration::from_millis(10))
            .run_until(tokio::time::sleep(LEASE * 7))
    };
    tokio::join!(worker(), worker());
    assert_eq!(counter.0.load(Ordering::SeqCst), 1);
    assert_eq!(queue.size().await.unwrap(), 0);
}

#[tokio::test]
async fn memory_failed_jobs() {
    manage_failed(Queue::memory()).await;
}

#[cfg(feature = "database")]
async fn exercise_database(db: chyabrung_db::Db) {
    let queue = Queue::database(db.clone()).await.unwrap();
    manage_failed(queue.clone()).await;
    survives_crashes(DatabaseBackend::new(db.clone()).await.unwrap()).await;
    queue.flush_failed().await.unwrap();
    long_job_runs_once(queue).await;
    skips_unreadable(db).await;
}

/// A stored job that can't be read goes to the failed jobs, and the queue goes on.
#[cfg(feature = "database")]
async fn skips_unreadable(db: chyabrung_db::Db) {
    let queue = Queue::database(db.clone()).await.unwrap();
    queue.flush_failed().await.unwrap();
    for (id, payload) in [("bad-1", "not json"), ("bad-2", "{}")] {
        db.table("chy_jobs")
            .insert(&serde_json::json!({ "id": id, "queue": "default", "payload": payload, "available_at": 1 }))
            .await
            .unwrap();
    }
    one_good_job_after_two_bad(queue).await;
}

#[cfg(any(feature = "database", feature = "redis"))]
async fn one_good_job_after_two_bad(queue: Queue) {
    queue.dispatch(Add { n: 5 }).await.unwrap();
    let counter = Counter::default();
    Worker::new(queue.clone()).register::<Add>().state(counter.clone()).drain().await.unwrap();
    assert_eq!(counter.0.load(Ordering::SeqCst), 5);
    let failed = queue.failed().await.unwrap();
    assert_eq!(failed.len(), 2);
    assert!(failed.iter().all(|j| j.last_error.as_deref().unwrap().contains("can't be read")));
    assert!(failed.iter().any(|j| j.payload == "not json"), "the stored text is kept");
    assert_eq!(queue.size().await.unwrap(), 0);
}

#[cfg(feature = "database")]
#[tokio::test]
async fn database_reservations() {
    exercise_database(chyabrung_db::Db::memory().await.unwrap()).await;
}

/// Runs on a real server when `CHY_TEST_MYSQL_URL` or `CHY_TEST_POSTGRES_URL`
/// is set (the `chy_*` job tables are dropped and recreated).
#[cfg(feature = "database")]
#[tokio::test]
async fn database_servers() {
    for var in ["CHY_TEST_MYSQL_URL", "CHY_TEST_POSTGRES_URL"] {
        let Ok(url) = std::env::var(var) else {
            eprintln!("skipped: set {var} to run against that server");
            continue;
        };
        let db = chyabrung_db::Db::connect(&url).await.unwrap();
        for table in ["chy_jobs", "chy_failed_jobs"] {
            db.execute_script(&format!("DROP TABLE IF EXISTS {table}")).await.unwrap();
        }
        exercise_database(db).await;
    }
}

/// Runs on a real server when `CHY_TEST_REDIS_URL` is set.
#[cfg(feature = "redis")]
#[tokio::test]
async fn redis_queue() {
    let Ok(url) = std::env::var("CHY_TEST_REDIS_URL") else {
        eprintln!("skipped: set CHY_TEST_REDIS_URL to run against Redis");
        return;
    };
    let run = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let backend = |name: &str| {
        let (url, prefix) = (url.clone(), format!("chy_test:{run}:{name}"));
        async move { RedisBackend::connect(&url, &prefix).await.unwrap() }
    };
    exercise(Queue::new(backend("basic").await)).await;
    manage_failed(Queue::new(backend("failed").await)).await;
    survives_crashes(backend("crash").await).await;
    long_job_runs_once(Queue::new(backend("long").await)).await;

    // Text that isn't JSON, and a job without its fields.
    let mut conn = redis::Client::open(url.as_str()).unwrap().get_multiplexed_async_connection().await.unwrap();
    let key = format!("chy_test:{run}:bad:queue:default");
    for bad in ["not json", r#"{"id":"bad-2"}"#] {
        redis::cmd("LPUSH").arg(&key).arg(bad).query_async::<()>(&mut conn).await.unwrap();
    }
    one_good_job_after_two_bad(Queue::new(backend("bad").await)).await;
}

#[cfg(feature = "redis")]
#[tokio::test]
async fn redis_gives_up_soon_without_a_server() {
    // A port nobody listens on.
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let connected = tokio::time::timeout(Duration::from_secs(30), Queue::redis(&format!("redis://127.0.0.1:{port}"))).await;
    assert!(connected.expect("an answer in time").is_err());
}
