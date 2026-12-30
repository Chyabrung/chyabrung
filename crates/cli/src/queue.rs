//! `chy queue:failed`, `queue:retry`, `queue:forget` and `queue:flush`.

use crate::util::{ok, CliResult};
use chyabrung_core::time::Timestamp;
use chyabrung_jobs::{Envelope, Queue};
use std::future::Future;
use std::time::{Duration, UNIX_EPOCH};

/// Open the app's queue and run `work` on it.
fn with_queue<F: Future<Output = chyabrung_core::Result<()>>>(redis: bool, work: impl FnOnce(Queue) -> F) -> CliResult {
    chyabrung_core::config::load_dotenv();
    crate::db::runtime()?.block_on(async {
        let queue = if redis {
            let url = chyabrung_core::config::env_value("REDIS_URL").unwrap_or_else(|| "redis://127.0.0.1:6379".into());
            Queue::redis(&url).await
        } else {
            Queue::database(crate::db::connect().await?).await
        };
        let queue = queue.map_err(|e| e.message().to_string())?;
        work(queue).await.map_err(|e| e.message().to_string())
    })
}

fn nothing(redis: bool) {
    if redis {
        ok("no failed jobs in the Redis queue");
    } else {
        ok("no failed jobs in the database queue (does the app use Redis? add --redis)");
    }
}

fn describe(job: &Envelope) -> String {
    let when = match job.failed_at {
        Some(ms) => Timestamp::from(UNIX_EPOCH + Duration::from_millis(ms)).to_string(),
        None => "unknown time".into(),
    };
    format!(
        "{}  {} on `{}`, {} attempts, {when}\n    {}",
        job.id,
        job.name,
        job.queue,
        job.attempts,
        job.last_error.as_deref().unwrap_or("no error message"),
    )
}

/// List the failed jobs.
pub fn failed(redis: bool) -> CliResult {
    with_queue(redis, |queue| async move {
        let jobs = queue.failed().await?;
        if jobs.is_empty() {
            nothing(redis);
            return Ok(());
        }
        for job in &jobs {
            println!("{}", describe(job));
        }
        let flag = if redis { " --redis" } else { "" };
        println!("\nRun one again with `chy queue:retry <id>{flag}`, or all with `chy queue:retry all{flag}`.");
        Ok(())
    })
}

fn not_found(id: &str) -> chyabrung_core::Error {
    chyabrung_core::Error::not_found(format!("No failed job has the id `{id}`. See `chy queue:failed`"))
}

/// Put failed jobs back on their queues.
pub fn retry(ids: &[String], redis: bool) -> CliResult {
    with_queue(redis, |queue| async move {
        if ids.iter().any(|id| id == "all") {
            match queue.retry_all_failed().await? {
                0 => nothing(redis),
                n => ok(&format!("{n} failed job(s) put back on the queue")),
            }
            return Ok(());
        }
        for id in ids {
            if !queue.retry_failed(id).await? {
                return Err(not_found(id));
            }
            ok(&format!("{id} put back on the queue"));
        }
        Ok(())
    })
}

/// Delete failed jobs.
pub fn forget(ids: &[String], redis: bool) -> CliResult {
    with_queue(redis, |queue| async move {
        for id in ids {
            if !queue.forget_failed(id).await? {
                return Err(not_found(id));
            }
            ok(&format!("deleted {id}"));
        }
        Ok(())
    })
}

/// Delete every failed job.
pub fn flush(redis: bool) -> CliResult {
    with_queue(redis, |queue| async move {
        match queue.flush_failed().await? {
            0 => nothing(redis),
            n => ok(&format!("deleted {n} failed job(s)")),
        }
        Ok(())
    })
}
