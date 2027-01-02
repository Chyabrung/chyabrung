# Background jobs

Enable `jobs` (memory queue) or `jobs-db` (database queue). Add `redis` for
the Redis queue.

## Defining a job

```sh
chy make:job SendInvoice
```

The first time, this turns on `jobs` in `Cargo.toml` when neither feature is on.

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

In an app with [tenants](tenancy.md#jobs), a job runs for the tenant that sent it.

## Failed jobs

A job that panics is treated like one that returns an error, and the panic message is kept.

A job that ran out of attempts is kept with its last error until you retry or
delete it:

```sh
chy queue:failed            # list them, with their ids
chy queue:retry <id>        # put one back on its queue, with all its attempts
chy queue:retry all
chy queue:forget <id>       # delete one
chy queue:flush             # delete them all
```

A stored job that can't be read is moved here too, so it doesn't block the others.

A worker that does not know a job, because it has no `.register::<..>()` for it, puts the job
back and tries again every 30 seconds. This happens during a deploy, when old workers still
run next to new ones. It does not use up an attempt. After a day the job moves to the failed jobs.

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

## At certain times

To put a job on the queue every night or every Monday, add it to the
[schedule](scheduling.md):

```rust
schedule.job(SendWeeklyDigest).weekly_on(Weekday::Monday, "08:00");
```

## Limits

When a service allows only so many calls, ask before each one:

```rust
rate_limit::attempt("invoice-api", Limit::per_minute(30)).await??;
```

Over the limit, the job goes back to the queue and runs when it is allowed again. This
does not use up one of its attempts. See [Rate limiting](rate-limiting.md).
