# Background jobs and scheduling

Enable `jobs` (memory queue) or `jobs-db` (database queue). Add `redis` for
the Redis queue.

## Defining a job

```sh
chy make:job SendInvoice
```

```rust
#[derive(Serialize, Deserialize)]
pub struct SendInvoice { pub order_id: i64 }

#[async_trait]
impl Job for SendInvoice {
    const NAME: &'static str = "send_invoice";

    fn max_attempts(&self) -> u32 { 5 }                           // default 3
    fn backoff(attempt: u32) -> Duration { Duration::from_secs(10 * attempt as u64) }   // default 2^n s

    async fn handle(&self, ctx: &JobContext) -> Result<()> {
        let db: Db = ctx.state()?;
        let mailer: Mailer = ctx.state()?;
        // ... returning Err retries with backoff; after max_attempts the job is marked failed
        Ok(())
    }
}
```

## Dispatching

```rust
let queue = Queue::database(db.clone()).await?;     // or Queue::memory(), Queue::redis(url).await?
App::new().state(queue.clone());

async fn checkout(State(queue): State<Queue>) -> Result<StatusCode> {
    queue.dispatch(SendInvoice { order_id: 7 }).await?;
    queue.on("emails").dispatch_later(SendReminder { id: 7 }, Duration::from_secs(3600)).await?;
    Ok(StatusCode::ACCEPTED)
}
```

## Running workers

```rust
let worker = Worker::new(queue.clone())
    .register::<SendInvoice>()
    .register::<SendReminder>()
    .queues(&["default", "emails"])      // checked in priority order
    .concurrency(8)
    .state(db.clone())
    .state(mailer);

tokio::spawn(worker.run_until(chyabrung::shutdown_signal()));   // finishes running jobs on shutdown
```

Run workers in the web process (as above) or in a separate binary. In tests,
`worker.drain().await?` processes everything that is ready.
`queue.failed().await?` lists jobs that ran out of attempts, with their last error.

| backend | delivery | notes |
|---------|----------|-------|
| memory | in-process | lost on restart; great for tests |
| database | at-least-once | `chy_jobs` / `chy_failed_jobs` tables; reserved jobs are retried after a 5-minute visibility timeout |
| Redis | at-most-once | ready list + delayed sorted set; a crash mid-job loses that job |

## Scheduler

```rust
Scheduler::new()
    .cron("0 3 * * *", "nightly-cleanup", || async { /* ... */ Ok(()) })?   // 5-field cron (UTC)
    .cron("*/30 * * * * *", "every-30s", || async { Ok(()) })?             // 6-field with seconds
    .every(Duration::from_secs(60), "heartbeat", move || {
        let queue = queue.clone();
        async move { queue.dispatch(Heartbeat).await.map(|_| ()) }       // schedule queued jobs
    })
    .run_until(chyabrung::shutdown_signal())
    .await;
```

Each run is spawned, so a slow task never delays the others. Errors are logged.
