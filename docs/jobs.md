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
    fn backoff(attempt: u32) -> Duration { (10 * attempt).seconds() }   // default 2^n s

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

async fn checkout(queue: Queue) -> Result<StatusCode> {
    queue.dispatch(SendInvoice { order_id: 7 }).await?;
    queue.on("emails").dispatch_later(SendReminder { id: 7 }, 1.hour()).await?;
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

A running job stays reserved for as long as it takes. If its worker crashes,
another worker starts the job again after 2 minutes (change it with
`.recover_after(5.minutes())`, the same on every worker). The crashed attempt
counts, so a job that keeps crashing its worker ends up in the failed jobs.
A job can therefore run more than once: make it safe to repeat.

| backend | delivery | notes |
|---------|----------|-------|
| memory | in-process | lost on restart; great for tests |
| database | at-least-once | `chy_jobs` / `chy_failed_jobs` tables, created automatically |
| Redis | at-least-once | keys starting with `chy:`; turn on persistence in Redis to keep jobs when Redis itself restarts |

## Failed jobs

A stored job that can't be read is moved here too, so it doesn't block the
others.

A job that ran out of attempts is kept with its last error until you retry or
delete it:

```sh
chy queue:failed            # list them, with their ids
chy queue:retry <id>        # put one back on its queue, with all its attempts
chy queue:retry all
chy queue:forget <id>       # delete one
chy queue:flush             # delete them all
```

The commands use the database queue. Add `--redis` if the app uses
`Queue::redis` (they read `REDIS_URL`). The memory queue lives inside the
running app, so only code can reach it:

```rust
for job in queue.failed().await? {
    println!("{} {}: {:?}", job.id, job.name, job.last_error);
}
queue.retry_failed(&id).await?;      // false if there is no such job
queue.retry_all_failed().await?;
queue.forget_failed(&id).await?;
queue.flush_failed().await?;
```

## Scheduler

```rust
Scheduler::new()
    .cron("0 3 * * *", "nightly-cleanup", || async { /* ... */ Ok(()) })?   // 5-field cron (UTC)
    .cron("*/30 * * * * *", "every-30s", || async { Ok(()) })?             // 6-field with seconds
    .every(1.minute(), "heartbeat", move || {
        let queue = queue.clone();
        async move { queue.dispatch(Heartbeat).await.map(|_| ()) }       // schedule queued jobs
    })
    .run_until(chyabrung::shutdown_signal())
    .await;
```

Each run is spawned, so a slow task never delays the others. Errors are logged.

### Several servers

Every server that runs the scheduler runs every task. To run each task on one
of them only, give the scheduler the queue they share (database or Redis):

```rust
Scheduler::new()
    .on_one_server(&queue)
    .cron("0 3 * * *", "nightly-report", || async { /* ... */ Ok(()) })?
```

- Give every task its own name: the servers use it to agree who runs it.
- `.every(1.hour())` then runs on the hour (UTC), not an hour after the app started.
- A run is skipped if the queue is unreachable, and it is not repeated if its
  server crashes. For work that must finish, dispatch a job from the task.
- Put tasks that each server must run itself in a second `Scheduler`.
