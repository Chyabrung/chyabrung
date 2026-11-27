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
    assert_eq!(queue.size().await.unwrap(), 1, "delayed job still waiting");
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
