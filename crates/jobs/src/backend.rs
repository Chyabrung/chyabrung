//! Queue storage backends.

use crate::now_ms;
use chyabrung_core::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

/// A serialized job with its bookkeeping.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Envelope {
    /// Unique id.
    pub id: String,
    /// Queue name.
    pub queue: String,
    /// Job type name ([`Job::NAME`](crate::Job::NAME)).
    pub name: String,
    /// Serialized job.
    pub payload: serde_json::Value,
    /// Attempts started so far.
    pub attempts: u32,
    /// Maximum attempts.
    pub max_attempts: u32,
    /// Unix ms when the job may run.
    pub available_at: u64,
    /// The last error message.
    pub last_error: Option<String>,
    /// Unix ms when the job ran out of attempts.
    pub failed_at: Option<u64>,
    /// Unix ms when a worker last reserved the job. It proves that the worker
    /// still owns the job: another worker taking over changes it.
    #[serde(skip)]
    pub reserved_at: u64,
}

impl Envelope {
    /// Stands in for a stored job that can't be read, so it can be moved to
    /// the failed jobs instead of blocking its queue.
    #[cfg(any(feature = "database", feature = "redis"))]
    fn unreadable(id: String, queue: &str, raw: String, error: &serde_json::Error) -> Self {
        tracing::error!("job {id} on `{queue}` can't be read and was moved to the failed jobs: {error}");
        Self {
            id,
            queue: queue.into(),
            name: "(unreadable)".into(),
            payload: raw.into(),
            attempts: 0,
            max_attempts: 1,
            available_at: 0,
            last_error: Some(format!("The stored job can't be read: {error}")),
            failed_at: Some(now_ms()),
            reserved_at: 0,
        }
    }

    /// The job as if it was just dispatched, with all its attempts.
    fn fresh(mut self) -> Self {
        self.attempts = 0;
        self.available_at = now_ms();
        self.last_error = None;
        self.failed_at = None;
        self
    }
}

/// Where queued jobs are stored.
///
/// `pop` reserves a job instead of removing it, so the job survives a worker
/// that crashes. `ack`, `release` and `fail` do nothing when the reservation
/// was lost to another worker.
#[async_trait::async_trait]
pub trait QueueBackend: Send + Sync {
    /// Enqueue.
    async fn push(&self, job: Envelope) -> Result<()>;
    /// Reserve the next available job on `queue` and count the attempt. A job
    /// whose reservation is older than `lease` is available again.
    async fn pop(&self, queue: &str, lease: Duration) -> Result<Option<Envelope>>;
    /// Renew the reservation of a running job (updates `reserved_at`).
    /// Returns `false` when the job is no longer reserved by this worker.
    async fn extend(&self, job: &mut Envelope) -> Result<bool>;
    /// Mark a reserved job as done.
    async fn ack(&self, job: &Envelope) -> Result<()>;
    /// Put a reserved job back for another attempt.
    async fn release(&self, job: Envelope) -> Result<()>;
    /// Move a reserved job to the failed list.
    async fn fail(&self, job: Envelope) -> Result<()>;
    /// Waiting jobs on a queue.
    async fn size(&self, queue: &str) -> Result<usize>;
    /// Failed jobs, oldest first.
    async fn failed(&self) -> Result<Vec<Envelope>>;
    /// Move a failed job back to its queue. Returns `false` if there is no such job.
    async fn retry_failed(&self, id: &str) -> Result<bool>;
    /// Delete a failed job. Returns `false` if there is no such job.
    async fn forget_failed(&self, id: &str) -> Result<bool>;
    /// Delete every failed job. Returns how many there were.
    async fn flush_failed(&self) -> Result<usize>;
    /// Claim the run of a scheduled task at `time` (unix ms). Only the first
    /// caller gets `true`; a time at or before the last claimed one gives `false`.
    async fn claim_run(&self, task: &str, time: u64) -> Result<bool>;
}

/// In-memory backend.
#[derive(Default)]
pub struct MemoryBackend {
    jobs: Mutex<Vec<Envelope>>,
    dead: Mutex<Vec<Envelope>>,
    runs: Mutex<HashMap<String, u64>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    match m.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    }
}

impl MemoryBackend {
    fn take_failed(&self, id: &str) -> Option<Envelope> {
        let mut dead = lock(&self.dead);
        let i = dead.iter().position(|j| j.id == id)?;
        Some(dead.remove(i))
    }
}

/// Jobs live as long as the process, so a popped job needs no reservation.
#[async_trait::async_trait]
impl QueueBackend for MemoryBackend {
    async fn push(&self, job: Envelope) -> Result<()> {
        lock(&self.jobs).push(job);
        Ok(())
    }
    async fn pop(&self, queue: &str, _lease: Duration) -> Result<Option<Envelope>> {
        let now = now_ms();
        let mut jobs = lock(&self.jobs);
        let idx = jobs
            .iter()
            .enumerate()
            .filter(|(_, j)| j.queue == queue && j.available_at <= now)
            .min_by_key(|(_, j)| j.available_at)
            .map(|(i, _)| i);
        Ok(idx.map(|i| {
            let mut job = jobs.remove(i);
            job.attempts += 1;
            job.reserved_at = now;
            job
        }))
    }
    async fn extend(&self, _job: &mut Envelope) -> Result<bool> {
        Ok(true)
    }
    async fn ack(&self, _job: &Envelope) -> Result<()> {
        Ok(())
    }
    async fn release(&self, job: Envelope) -> Result<()> {
        self.push(job).await
    }
    async fn fail(&self, job: Envelope) -> Result<()> {
        lock(&self.dead).push(job);
        Ok(())
    }
    async fn size(&self, queue: &str) -> Result<usize> {
        Ok(lock(&self.jobs).iter().filter(|j| j.queue == queue).count())
    }
    async fn failed(&self) -> Result<Vec<Envelope>> {
        Ok(lock(&self.dead).clone())
    }
    async fn retry_failed(&self, id: &str) -> Result<bool> {
        let Some(job) = self.take_failed(id) else { return Ok(false) };
        self.push(job.fresh()).await?;
        Ok(true)
    }
    async fn forget_failed(&self, id: &str) -> Result<bool> {
        Ok(self.take_failed(id).is_some())
    }
    async fn flush_failed(&self) -> Result<usize> {
        Ok(lock(&self.dead).drain(..).count())
    }
    async fn claim_run(&self, task: &str, time: u64) -> Result<bool> {
        let mut runs = lock(&self.runs);
        let last = runs.entry(task.to_string()).or_default();
        let first = time > *last;
        if first {
            *last = time;
        }
        Ok(first)
    }
}

#[cfg(feature = "redis")]
pub use redis_backend::RedisBackend;

#[cfg(feature = "redis")]
mod redis_backend {
    use super::*;
    use chyabrung_core::Error;
    use redis::Script;

    fn err(e: redis::RedisError) -> Error {
        Error::unavailable(format!("Redis queue error: {e}")).with_source(e)
    }

    /// Returns abandoned jobs to the queue, moves due delayed jobs there, then
    /// reserves the next one. Abandoned attempts are counted in a hash of their
    /// own because the stored job still has the count from before the attempt.
    const POP: &str = r"
local ready, delayed, reserved, data, lost = KEYS[1], KEYS[2], KEYS[3], KEYS[4], KEYS[5]
for _, id in ipairs(redis.call('ZRANGEBYSCORE', reserved, '-inf', '(' .. ARGV[2], 'LIMIT', 0, 50)) do
  local job = redis.call('HGET', data, id)
  redis.call('ZREM', reserved, id)
  redis.call('HDEL', data, id)
  if job then
    redis.call('HINCRBY', lost, id, 1)
    redis.call('RPUSH', ready, job)
  end
end
for _, job in ipairs(redis.call('ZRANGEBYSCORE', delayed, '-inf', ARGV[1], 'LIMIT', 0, 50)) do
  redis.call('ZREM', delayed, job)
  redis.call('LPUSH', ready, job)
end
local job = redis.call('RPOP', ready)
if not job then return false end
local ok, decoded = pcall(cjson.decode, job)
local id = ok and type(decoded) == 'table' and decoded.id
if type(id) ~= 'string' then return {job, -1} end
redis.call('ZADD', reserved, ARGV[1], id)
redis.call('HSET', data, id, job)
return {job, tonumber(redis.call('HGET', lost, id) or 0)}
";

    const EXTEND: &str = r"
if tonumber(redis.call('ZSCORE', KEYS[1], ARGV[1]) or -1) ~= tonumber(ARGV[2]) then return 0 end
redis.call('ZADD', KEYS[1], ARGV[3], ARGV[1])
return 1
";

    /// Ends a reservation and moves the job on: `ack`, `release`, `delay` or `fail`.
    const FINISH: &str = r"
if tonumber(redis.call('ZSCORE', KEYS[1], ARGV[1]) or -1) ~= tonumber(ARGV[2]) then return 0 end
redis.call('ZREM', KEYS[1], ARGV[1])
redis.call('HDEL', KEYS[2], ARGV[1])
redis.call('HDEL', KEYS[3], ARGV[1])
if ARGV[3] == 'delay' then
  redis.call('ZADD', KEYS[4], ARGV[5], ARGV[4])
elseif ARGV[3] ~= 'ack' then
  redis.call('LPUSH', KEYS[4], ARGV[4])
end
return 1
";

    const RETRY_FAILED: &str = r"
if redis.call('LREM', KEYS[1], 1, ARGV[1]) == 0 then return 0 end
redis.call('LPUSH', KEYS[2], ARGV[2])
return 1
";

    const FLUSH_FAILED: &str = r"
local n = redis.call('LLEN', KEYS[1])
redis.call('DEL', KEYS[1])
return n
";

    const CLAIM_RUN: &str = r"
if tonumber(redis.call('HGET', KEYS[1], ARGV[1]) or 0) >= tonumber(ARGV[2]) then return 0 end
redis.call('HSET', KEYS[1], ARGV[1], ARGV[2])
return 1
";

    /// Redis backend with reservation (at-least-once delivery): a list per
    /// queue for ready jobs and sorted sets for delayed and reserved ones.
    pub struct RedisBackend {
        conn: redis::aio::ConnectionManager,
        prefix: String,
    }

    impl RedisBackend {
        /// Connect.
        pub async fn connect(url: &str, prefix: &str) -> Result<Self> {
            let client = redis::Client::open(url).map_err(err)?;
            let conn = redis::aio::ConnectionManager::new(client).await.map_err(err)?;
            Ok(Self { conn, prefix: prefix.into() })
        }
        fn key(&self, kind: &str, q: &str) -> String {
            format!("{}:{kind}:{q}", self.prefix)
        }
        fn ready(&self, q: &str) -> String {
            self.key("queue", q)
        }
        fn delayed(&self, q: &str) -> String {
            self.key("delayed", q)
        }
        fn reserved(&self, q: &str) -> String {
            self.key("reserved", q)
        }
        fn reserved_data(&self, q: &str) -> String {
            self.key("reserved_jobs", q)
        }
        fn lost(&self, q: &str) -> String {
            self.key("lost_attempts", q)
        }
        fn dead(&self) -> String {
            format!("{}:failed", self.prefix)
        }

        async fn finish(&self, job: &Envelope, how: &str, target: String) -> Result<()> {
            Script::new(FINISH)
                .key(self.reserved(&job.queue))
                .key(self.reserved_data(&job.queue))
                .key(self.lost(&job.queue))
                .key(target)
                .arg(&job.id)
                .arg(job.reserved_at)
                .arg(how)
                .arg(serde_json::to_string(job)?)
                .arg(job.available_at)
                .invoke_async::<i64>(&mut self.conn.clone())
                .await
                .map(|_| ())
                .map_err(err)
        }

        async fn failed_raw(&self) -> Result<Vec<(String, Envelope)>> {
            let raw: Vec<String> =
                redis::cmd("LRANGE").arg(self.dead()).arg(0).arg(-1).query_async(&mut self.conn.clone()).await.map_err(err)?;
            Ok(raw.into_iter().rev().filter_map(|r| serde_json::from_str(&r).ok().map(|job| (r, job))).collect())
        }
    }

    #[async_trait::async_trait]
    impl QueueBackend for RedisBackend {
        async fn push(&self, job: Envelope) -> Result<()> {
            let mut c = self.conn.clone();
            let data = serde_json::to_string(&job)?;
            if job.available_at > now_ms() {
                redis::cmd("ZADD").arg(self.delayed(&job.queue)).arg(job.available_at).arg(data).query_async::<()>(&mut c).await.map_err(err)
            } else {
                redis::cmd("LPUSH").arg(self.ready(&job.queue)).arg(data).query_async::<()>(&mut c).await.map_err(err)
            }
        }
        async fn pop(&self, queue: &str, lease: Duration) -> Result<Option<Envelope>> {
            let now = now_ms();
            let popped: Option<(String, i64)> = Script::new(POP)
                .key(self.ready(queue))
                .key(self.delayed(queue))
                .key(self.reserved(queue))
                .key(self.reserved_data(queue))
                .key(self.lost(queue))
                .arg(now)
                .arg(now.saturating_sub(lease.as_millis() as u64))
                .invoke_async(&mut self.conn.clone())
                .await
                .map_err(err)?;
            let Some((raw, lost)) = popped else { return Ok(None) };
            let mut job: Envelope = match serde_json::from_str(&raw) {
                Ok(job) => job,
                Err(e) => {
                    let id = serde_json::from_str::<serde_json::Value>(&raw).ok().and_then(|v| v["id"].as_str().map(str::to_owned));
                    let mut job = Envelope::unreadable(id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string()), queue, raw, &e);
                    if lost < 0 {
                        // Never reserved: there was no id to reserve it by.
                        let data = serde_json::to_string(&job)?;
                        redis::cmd("LPUSH").arg(self.dead()).arg(data).query_async::<()>(&mut self.conn.clone()).await.map_err(err)?;
                    } else {
                        job.reserved_at = now;
                        self.finish(&job, "fail", self.dead()).await?;
                    }
                    return Box::pin(self.pop(queue, lease)).await;
                }
            };
            job.attempts += u32::try_from(lost).unwrap_or(0) + 1;
            job.reserved_at = now;
            Ok(Some(job))
        }
        async fn extend(&self, job: &mut Envelope) -> Result<bool> {
            let now = now_ms();
            let owned: bool = Script::new(EXTEND)
                .key(self.reserved(&job.queue))
                .arg(&job.id)
                .arg(job.reserved_at)
                .arg(now)
                .invoke_async(&mut self.conn.clone())
                .await
                .map_err(err)?;
            if owned {
                job.reserved_at = now;
            }
            Ok(owned)
        }
        async fn ack(&self, job: &Envelope) -> Result<()> {
            self.finish(job, "ack", self.ready(&job.queue)).await
        }
        async fn release(&self, job: Envelope) -> Result<()> {
            if job.available_at > now_ms() {
                self.finish(&job, "delay", self.delayed(&job.queue)).await
            } else {
                self.finish(&job, "release", self.ready(&job.queue)).await
            }
        }
        async fn fail(&self, job: Envelope) -> Result<()> {
            self.finish(&job, "fail", self.dead()).await
        }
        async fn size(&self, queue: &str) -> Result<usize> {
            let mut c = self.conn.clone();
            let a: usize = redis::cmd("LLEN").arg(self.ready(queue)).query_async(&mut c).await.map_err(err)?;
            let b: usize = redis::cmd("ZCARD").arg(self.delayed(queue)).query_async(&mut c).await.map_err(err)?;
            Ok(a + b)
        }
        async fn failed(&self) -> Result<Vec<Envelope>> {
            Ok(self.failed_raw().await?.into_iter().map(|(_, job)| job).collect())
        }
        async fn retry_failed(&self, id: &str) -> Result<bool> {
            let Some((raw, job)) = self.failed_raw().await?.into_iter().find(|(_, j)| j.id == id) else { return Ok(false) };
            let job = job.fresh();
            Script::new(RETRY_FAILED)
                .key(self.dead())
                .key(self.ready(&job.queue))
                .arg(raw)
                .arg(serde_json::to_string(&job)?)
                .invoke_async(&mut self.conn.clone())
                .await
                .map_err(err)
        }
        async fn forget_failed(&self, id: &str) -> Result<bool> {
            let Some((raw, _)) = self.failed_raw().await?.into_iter().find(|(_, j)| j.id == id) else { return Ok(false) };
            redis::cmd("LREM").arg(self.dead()).arg(1).arg(raw).query_async(&mut self.conn.clone()).await.map_err(err)
        }
        async fn flush_failed(&self) -> Result<usize> {
            Script::new(FLUSH_FAILED).key(self.dead()).invoke_async(&mut self.conn.clone()).await.map_err(err)
        }
        async fn claim_run(&self, task: &str, time: u64) -> Result<bool> {
            Script::new(CLAIM_RUN)
                .key(format!("{}:schedule", self.prefix))
                .arg(task)
                .arg(time)
                .invoke_async(&mut self.conn.clone())
                .await
                .map_err(err)
        }
    }
}

#[cfg(feature = "database")]
pub use db_backend::DatabaseBackend;

#[cfg(feature = "database")]
mod db_backend {
    use super::*;
    use chyabrung_db::{Db, Dialect, QueryBuilder, Value};

    /// Database backend with reservation (at-least-once delivery).
    ///
    /// Tables `chy_jobs`, `chy_failed_jobs` and `chy_schedule` are created automatically.
    pub struct DatabaseBackend {
        db: Db,
    }

    #[derive(serde::Deserialize)]
    struct Row {
        id: String,
        payload: String,
    }

    impl DatabaseBackend {
        /// Create (and migrate) the job tables.
        pub async fn new(db: Db) -> Result<Self> {
            if chyabrung_core::check::only_looking() {
                return Ok(Self { db });
            }
            // MySQL has no `CREATE INDEX IF NOT EXISTS`, and its TEXT holds only 64 KB.
            let mysql = db.dialect() == Dialect::MySql;
            let text = if mysql { "LONGTEXT" } else { "TEXT" };
            let index = if mysql { ", INDEX chy_jobs_next (queue, available_at)" } else { "" };
            let mut statements = vec![
                format!("CREATE TABLE IF NOT EXISTS chy_jobs (id VARCHAR(64) PRIMARY KEY, queue VARCHAR(255) NOT NULL, payload {text} NOT NULL, available_at BIGINT NOT NULL, reserved_at BIGINT NULL{index})"),
                format!("CREATE TABLE IF NOT EXISTS chy_failed_jobs (id VARCHAR(64) PRIMARY KEY, queue VARCHAR(255) NOT NULL, payload {text} NOT NULL, failed_at BIGINT NOT NULL)"),
                "CREATE TABLE IF NOT EXISTS chy_schedule (task VARCHAR(255) PRIMARY KEY, last_run BIGINT NOT NULL)".to_string(),
            ];
            if !mysql {
                statements.push("CREATE INDEX IF NOT EXISTS chy_jobs_next ON chy_jobs (queue, available_at)".into());
            }
            for sql in statements {
                db.execute(&sql, Vec::<Value>::new()).await?;
            }
            Ok(Self { db })
        }
    }

    enum Taken {
        Job(Box<Envelope>),
        Nothing,
        /// Another worker was faster, or the job could not be read.
        Again,
    }

    async fn take(db: &Db, queue: &str, lease: Duration) -> Result<Taken> {
        const FREE: &str = "reserved_at IS NULL OR reserved_at < ?";
        let now = now_ms();
        let stale = now.saturating_sub(lease.as_millis() as u64) as i64;
        let mut next = db
            .table("chy_jobs")
            .select(&["id", "payload"])
            .where_("queue", queue)
            .where_op("available_at", "<=", now as i64)
            .where_raw(FREE, [Value::Int(stale)])
            .order_by("available_at");
        if db.dialect() == Dialect::Postgres {
            next = next.lock_for_update_skip_locked();
        }
        let Some(row) = next.first::<Row>().await? else { return Ok(Taken::Nothing) };
        let mine = db.table("chy_jobs").where_("id", row.id.clone()).where_raw(FREE, [Value::Int(stale)]);
        let mut job: Envelope = match serde_json::from_str(&row.payload) {
            Ok(job) => job,
            Err(e) => {
                if mine.delete().await? == 1 {
                    keep_failed(db, &Envelope::unreadable(row.id, queue, row.payload, &e)).await?;
                }
                return Ok(Taken::Again);
            }
        };
        job.attempts += 1;
        job.reserved_at = now;
        let claimed = mine.update(&serde_json::json!({ "payload": serde_json::to_string(&job)?, "reserved_at": now as i64 })).await?;
        Ok(if claimed == 1 { Taken::Job(Box::new(job)) } else { Taken::Again })
    }

    async fn keep_failed(db: &Db, job: &Envelope) -> Result<()> {
        db.table("chy_failed_jobs")
            .insert(&serde_json::json!({
                "id": job.id, "queue": job.queue, "payload": serde_json::to_string(job)?,
                "failed_at": job.failed_at.unwrap_or_else(now_ms) as i64,
            }))
            .await
            .map(|_| ())
    }

    /// The row of a job, only while this worker has it reserved.
    fn owned(db: &Db, job: &Envelope) -> QueryBuilder {
        db.table("chy_jobs").where_("id", job.id.clone()).where_("reserved_at", job.reserved_at as i64)
    }

    #[async_trait::async_trait]
    impl QueueBackend for DatabaseBackend {
        async fn push(&self, job: Envelope) -> Result<()> {
            insert(&self.db, &job).await
        }
        async fn pop(&self, queue: &str, lease: Duration) -> Result<Option<Envelope>> {
            loop {
                // Workers of PostgreSQL skip the rows others are taking, so
                // each gets a job at once. Elsewhere the update decides.
                let taken = if self.db.dialect() == Dialect::Postgres {
                    self.db.transaction(|tx| async move { take(&tx, queue, lease).await }).await?
                } else {
                    take(&self.db, queue, lease).await?
                };
                match taken {
                    Taken::Job(job) => return Ok(Some(*job)),
                    Taken::Nothing => return Ok(None),
                    Taken::Again => {}
                }
            }
        }
        async fn extend(&self, job: &mut Envelope) -> Result<bool> {
            let now = now_ms();
            let renewed = owned(&self.db, job).update(&serde_json::json!({ "reserved_at": now as i64 })).await? == 1;
            if renewed {
                job.reserved_at = now;
            }
            Ok(renewed)
        }
        async fn ack(&self, job: &Envelope) -> Result<()> {
            owned(&self.db, job).delete().await.map(|_| ())
        }
        async fn release(&self, job: Envelope) -> Result<()> {
            owned(&self.db, &job)
                .update(&serde_json::json!({
                    "payload": serde_json::to_string(&job)?, "available_at": job.available_at as i64, "reserved_at": null,
                }))
                .await
                .map(|_| ())
        }
        async fn fail(&self, job: Envelope) -> Result<()> {
            self.db
                .transaction(|tx| async move {
                    if owned(&tx, &job).delete().await? == 1 {
                        keep_failed(&tx, &job).await?;
                    }
                    Ok(())
                })
                .await
        }
        async fn size(&self, queue: &str) -> Result<usize> {
            Ok(self.db.table("chy_jobs").where_("queue", queue).count().await? as usize)
        }
        async fn failed(&self) -> Result<Vec<Envelope>> {
            let rows: Vec<String> = self.db.table("chy_failed_jobs").order_by("failed_at").pluck("payload").await?;
            Ok(rows.into_iter().filter_map(|r| serde_json::from_str(&r).ok()).collect())
        }
        async fn retry_failed(&self, id: &str) -> Result<bool> {
            let id = id.to_string();
            self.db
                .transaction(|tx| async move {
                    let failed = tx.table("chy_failed_jobs").where_("id", id);
                    let row: Option<Row> = failed.clone().select(&["id", "payload"]).first().await?;
                    let Some(row) = row else { return Ok(false) };
                    let job: Envelope = serde_json::from_str(&row.payload)?;
                    if failed.delete().await? == 0 {
                        return Ok(false);
                    }
                    insert(&tx, &job.fresh()).await?;
                    Ok(true)
                })
                .await
        }
        async fn forget_failed(&self, id: &str) -> Result<bool> {
            Ok(self.db.table("chy_failed_jobs").where_("id", id).delete().await? > 0)
        }
        async fn flush_failed(&self) -> Result<usize> {
            Ok(self.db.table("chy_failed_jobs").delete().await? as usize)
        }
        async fn claim_run(&self, task: &str, time: u64) -> Result<bool> {
            let time = time as i64;
            let runs = self.db.table("chy_schedule");
            let newer = runs.clone().where_("task", task).where_op("last_run", "<", time);
            if newer.update(&serde_json::json!({ "last_run": time })).await? == 1 {
                return Ok(true);
            }
            Ok(runs.insert_or_ignore(&[serde_json::json!({ "task": task, "last_run": time })]).await? == 1)
        }
    }

    async fn insert(db: &Db, job: &Envelope) -> Result<()> {
        db.table("chy_jobs")
            .insert(&serde_json::json!({
                "id": job.id, "queue": job.queue, "payload": serde_json::to_string(job)?,
                "available_at": job.available_at as i64,
            }))
            .await
            .map(|_| ())
    }
}
