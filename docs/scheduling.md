# Scheduling tasks

Run code by itself at certain times: every minute, every night, on Mondays at eight.

```rust
// src/schedule.rs
use chyabrung::prelude::*;

pub fn schedule(schedule: &mut Schedule) {
    schedule.call(delete_old_drafts).daily();
}

async fn delete_old_drafts() -> Result<()> {
    Post::query().where_("draft", true).where_op("created_at", "<", now().minus(1.month())).delete().await?;
    Ok(())
}
```

```rust
// src/lib.rs
App::new().schedule(schedule::schedule)
```

`chy make:schedule` creates the file and adds the line. That is all: the tasks run
inside your app, next to the server, so there is no cron job to set up. They run
while the app runs, also under `chy dev`.

## Tasks

`call` takes an async function or a closure. It returns nothing or a `Result`, and
can ask for what the app has, as a handler does:

```rust
async fn send_reminders(db: Db, mailer: Mailer) -> Result<()> { /* ... */ }
```

Work that takes long, or must be tried again when it fails, belongs in a
[job](jobs.md). `job` puts one on the queue:

```rust
schedule.job(SendWeeklyDigest).weekly_on(Weekday::Monday, "08:00");
schedule.job_on("emails", SendWeeklyDigest).fridays().at("17:00");
```

## How often

| Method | Runs |
|---|---|
| `.every_second()`, `.every_two_seconds()`, `.every_five_seconds()`, `.every_ten_seconds()`, `.every_fifteen_seconds()`, `.every_twenty_seconds()`, `.every_thirty_seconds()` | several times a minute |
| `.every_minute()`, `.every_two_minutes()`, `.every_three_minutes()`, `.every_four_minutes()`, `.every_five_minutes()`, `.every_ten_minutes()`, `.every_fifteen_minutes()`, `.every_thirty_minutes()` | every so many minutes |
| `.hourly()`, `.hourly_at(17)` | every hour, on the hour or at minute 17 |
| `.every_two_hours()`, `.every_three_hours()`, `.every_four_hours()`, `.every_six_hours()` | every so many hours, from midnight |
| `.daily()`, `.daily_at("13:00")` | every day, at midnight or at a time |
| `.twice_daily(1, 13)`, `.twice_daily_at(1, 13, 15)` | at 1:00 and 13:00, or at 1:15 and 13:15 |
| `.weekly()`, `.weekly_on(Weekday::Monday, "8:00")` | on Sunday at midnight, or on a day at a time |
| `.monthly()`, `.monthly_on(4, "15:00")` | on the 1st, or on the 4th at 15:00 |
| `.days_of_month([1, 10, 20])`, `.twice_monthly(1, 16, "13:00")` | on these days of the month |
| `.last_day_of_month("15:00")` | on the 28th, 29th, 30th or 31st |
| `.quarterly()`, `.quarterly_on(4, "14:00")` | in January, April, July and October |
| `.yearly()`, `.yearly_on(6, 1, "17:00")` | on January 1st, or on June 1st at 17:00 |
| `.cron("*/5 8-17 * * MON-FRI")` | when the cron expression says: minute, hour, day, month, weekday |

Without any of these a task runs every minute. A month without a 31st skips
`.monthly_on(31, ..)`.

## Only sometimes

Add these after the ones above:

```rust
schedule.call(sync_stock).hourly().weekdays().between("08:00", "17:00");
schedule.call(send_report).weekly().mondays().at("13:00");
```

| Method | Only runs |
|---|---|
| `.weekdays()`, `.weekends()` | from Monday to Friday, or on Saturday and Sunday |
| `.mondays()` … `.sundays()` | on that day |
| `.days([Weekday::Sunday, Weekday::Wednesday])` | on these days |
| `.at("13:00")` | at this time of the day |
| `.between("8:00", "17:00")` | from one time to another |
| `.unless_between("23:00", "4:00")` | outside of these times |
| `.when(..)`, `.skip(..)` | if your code says so |
| `.environments(["production"])` | where `APP_ENV` is one of these |

`when` and `skip` take a closure that gives `true` or `false`:

```rust
schedule.call(send_offers).daily().when(|| async { Offer::query().exists().await });
```

## Timezones

Times are in UTC. Choose another timezone for one task, or for all of them:

```rust
schedule.timezone("Asia/Kathmandu");
schedule.call(open_shop).daily_at("08:00");
schedule.call(call_london).daily_at("08:00").timezone("Europe/London");
```

Where clocks change in spring and autumn, a time in the hour that changes can be
skipped or come twice. Choose another hour for tasks where that matters.

## No two at a time

A task that takes longer than the time between two runs would run twice at once.
To leave out the run that would overlap:

```rust
schedule.call(import_orders).every_five_minutes().without_overlapping();
```

Tasks that run several times a minute never overlap.

## Several servers

Each server that runs the app runs the schedule. For a task that only one of them
should do:

```rust
schedule.call(send_report).fridays().at("17:00").on_one_runner();
```

The first server to start the task runs it, the others leave it out. They agree
through the [cache](cache.md), so set `CACHE_STORE` to one they share: `redis` or
`database`. `without_overlapping` counts across servers in the same way.

A task is known by the name of its function. If one function is in the schedule
twice, give each its own name with `.name("report-monday")`.

## When something goes wrong

A failed task is written to the log, and it runs again at its next time. To do more:

```rust
schedule
    .call(back_up)
    .daily()
    .on_success(|| async { tracing::info!("the backup is made") })
    .on_failure(|error| async move { tell_admin(error.message()).await });
```

- A wrong time such as `"25:00"` stops the app at its start and says which line it is in.
- Runs missed while the app was off are not made up for.
- When the app stops, it waits for the tasks that are running, up to its
  [shutdown timeout](deployment.md).
- A server that sleeps without visitors, as on Cloudflare Containers, runs no tasks
  while it sleeps.

## See and try

```sh
chy schedule:list                      # every task, and when it runs next
chy schedule:run delete_old_drafts     # run one now
```

```
TASK               WHEN         TIMEZONE  NEXT RUN
delete_old_drafts  0 0 * * *    UTC       2027-01-01 00:00 (in 13 hours)
sync_stock         0 * * * 1-5  UTC       2026-12-31 11:00 (in 23 minutes)
```

In tests, call the function: `delete_old_drafts().await?`.
