//! Queue storage backends.

use crate::now_ms;
use chyabrung_core::Result;
use serde::{Deserialize, Serialize};
use std::sync::Mutex;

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
    /// Attempts made so far.
    pub attempts: u32,
    /// Maximum attempts.
    pub max_attempts: u32,
    /// Unix ms when the job may run.
    pub available_at: u64,
    /// The last error message.
    pub last_error: Option<String>,
}

/// Where queued jobs are stored.
#[async_trait::async_trait]
pub trait QueueBackend: Send + Sync {
    /// Enqueue.
    async fn push(&self, job: Envelope) -> Result<()>;
    /// Reserve the next available job on `queue`.
    async fn pop(&self, queue: &str) -> Result<Option<Envelope>>;
    /// Mark a reserved job as done.
    async fn ack(&self, job: &Envelope) -> Result<()>;
    /// Re-enqueue a reserved job for another attempt.
    async fn retry(&self, job: Envelope) -> Result<()>;
    /// Move a job to the failed list.
    async fn fail(&self, job: Envelope) -> Result<()>;
    /// Waiting jobs on a queue.
    async fn size(&self, queue: &str) -> Result<usize>;
    /// Failed jobs.
    async fn failed(&self) -> Result<Vec<Envelope>>;
}

/// In-memory backend.
#[derive(Default)]
pub struct MemoryBackend {
    jobs: Mutex<Vec<Envelope>>,
    dead: Mutex<Vec<Envelope>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    match m.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    }
}

#[async_trait::async_trait]
impl QueueBackend for MemoryBackend {
    async fn push(&self, job: Envelope) -> Result<()> {
        lock(&self.jobs).push(job);
        Ok(())
    }
    async fn pop(&self, queue: &str) -> Result<Option<Envelope>> {
        let now = now_ms();
        let mut jobs = lock(&self.jobs);
        let idx = jobs
            .iter()
            .enumerate()
            .filter(|(_, j)| j.queue == queue && j.available_at <= now)
            .min_by_key(|(_, j)| j.available_at)
            .map(|(i, _)| i);
        Ok(idx.map(|i| jobs.remove(i)))
    }
    async fn ack(&self, _job: &Envelope) -> Result<()> {
        Ok(())
    }
    async fn retry(&self, job: Envelope) -> Result<()> {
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
}

#[cfg(feature = "redis")]
pub use redis_backend::RedisBackend;

#[cfg(feature = "redis")]
mod redis_backend {
    use super::*;
    use chyabrung_core::Error;

    fn err(e: redis::RedisError) -> Error {
        Error::unavailable(format!("Redis queue error: {e}")).with_source(e)
    }

    /// Redis backend: a list per queue for ready jobs and a sorted set for delayed ones.
    ///
    /// Note: a job popped by a worker that crashes before finishing is lost
    /// (no visibility timeout). Use the database backend for at-least-once delivery.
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
        fn ready(&self, q: &str) -> String {
            format!("{}:queue:{q}", self.prefix)
        }
        fn delayed(&self, q: &str) -> String {
            format!("{}:delayed:{q}", self.prefix)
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
        async fn pop(&self, queue: &str) -> Result<Option<Envelope>> {
            let mut c = self.conn.clone();
            let due: Vec<String> = redis::cmd("ZRANGEBYSCORE")
                .arg(self.delayed(queue)).arg("-inf").arg(now_ms()).arg("LIMIT").arg(0).arg(50)
                .query_async(&mut c).await.map_err(err)?;
            for d in due {
                let removed: i64 = redis::cmd("ZREM").arg(self.delayed(queue)).arg(&d).query_async(&mut c).await.map_err(err)?;
                if removed == 1 {
                    redis::cmd("LPUSH").arg(self.ready(queue)).arg(&d).query_async::<()>(&mut c).await.map_err(err)?;
                }
            }
            let raw: Option<String> = redis::cmd("RPOP").arg(self.ready(queue)).query_async(&mut c).await.map_err(err)?;
            Ok(raw.and_then(|r| serde_json::from_str(&r).ok()))
        }
        async fn ack(&self, _job: &Envelope) -> Result<()> {
            Ok(())
        }
        async fn retry(&self, job: Envelope) -> Result<()> {
            self.push(job).await
        }
        async fn fail(&self, job: Envelope) -> Result<()> {
            let mut c = self.conn.clone();
            redis::cmd("LPUSH").arg(format!("{}:failed", self.prefix)).arg(serde_json::to_string(&job)?).query_async::<()>(&mut c).await.map_err(err)
        }
        async fn size(&self, queue: &str) -> Result<usize> {
            let mut c = self.conn.clone();
            let a: usize = redis::cmd("LLEN").arg(self.ready(queue)).query_async(&mut c).await.map_err(err)?;
            let b: usize = redis::cmd("ZCARD").arg(self.delayed(queue)).query_async(&mut c).await.map_err(err)?;
            Ok(a + b)
        }
        async fn failed(&self) -> Result<Vec<Envelope>> {
            let mut c = self.conn.clone();
            let raw: Vec<String> = redis::cmd("LRANGE").arg(format!("{}:failed", self.prefix)).arg(0).arg(-1).query_async(&mut c).await.map_err(err)?;
            Ok(raw.into_iter().filter_map(|r| serde_json::from_str(&r).ok()).collect())
        }
    }
}

#[cfg(feature = "database")]
pub use db_backend::DatabaseBackend;

#[cfg(feature = "database")]
mod db_backend {
    use super::*;
    use chyabrung_db::{Db, Value};

    /// Database backend with reservation (at-least-once delivery).
    ///
    /// Tables `chy_jobs` and `chy_failed_jobs` are created automatically.
    /// Jobs reserved for longer than the visibility timeout (5 minutes) are retried.
    pub struct DatabaseBackend {
        db: Db,
        visibility_ms: u64,
    }

    #[derive(serde::Deserialize)]
    struct Row {
        id: String,
        payload: String,
    }

    impl DatabaseBackend {
        /// Create (and migrate) the job tables.
        pub async fn new(db: Db) -> Result<Self> {
            db.execute(
                "CREATE TABLE IF NOT EXISTS chy_jobs (id VARCHAR(64) PRIMARY KEY, queue VARCHAR(255) NOT NULL, payload TEXT NOT NULL, available_at BIGINT NOT NULL, reserved_at BIGINT NULL)",
                Vec::<Value>::new(),
            )
            .await?;
            db.execute(
                "CREATE TABLE IF NOT EXISTS chy_failed_jobs (id VARCHAR(64) PRIMARY KEY, queue VARCHAR(255) NOT NULL, payload TEXT NOT NULL, failed_at BIGINT NOT NULL)",
                Vec::<Value>::new(),
            )
            .await?;
            Ok(Self { db, visibility_ms: 5 * 60 * 1000 })
        }
    }

    #[async_trait::async_trait]
    impl QueueBackend for DatabaseBackend {
        async fn push(&self, job: Envelope) -> Result<()> {
            self.db
                .table("chy_jobs")
                .insert(&serde_json::json!({
                    "id": job.id, "queue": job.queue, "payload": serde_json::to_string(&job)?,
                    "available_at": job.available_at as i64,
                }))
                .await
                .map(|_| ())
        }
        async fn pop(&self, queue: &str) -> Result<Option<Envelope>> {
            let now = now_ms() as i64;
            let stale = now - self.visibility_ms as i64;
            for _ in 0..5 {
                let row: Option<Row> = self
                    .db
                    .table("chy_jobs")
                    .select(&["id", "payload"])
                    .where_("queue", queue)
                    .where_op("available_at", "<=", now)
                    .where_raw("reserved_at IS NULL OR reserved_at < ?", [Value::Int(stale)])
                    .order_by("available_at")
                    .first()
                    .await?;
                let Some(row) = row else { return Ok(None) };
                let claimed = self
                    .db
                    .table("chy_jobs")
                    .where_("id", row.id.clone())
                    .where_raw("reserved_at IS NULL OR reserved_at < ?", [Value::Int(stale)])
                    .update(&serde_json::json!({ "reserved_at": now }))
                    .await?;
                if claimed == 1 {
                    return Ok(serde_json::from_str(&row.payload).ok());
                }
            }
            Ok(None)
        }
        async fn ack(&self, job: &Envelope) -> Result<()> {
            self.db.table("chy_jobs").where_("id", job.id.clone()).delete().await.map(|_| ())
        }
        async fn retry(&self, job: Envelope) -> Result<()> {
            self.db
                .table("chy_jobs")
                .where_("id", job.id.clone())
                .update(&serde_json::json!({
                    "payload": serde_json::to_string(&job)?, "available_at": job.available_at as i64, "reserved_at": null,
                }))
                .await
                .map(|_| ())
        }
        async fn fail(&self, job: Envelope) -> Result<()> {
            let db = self.db.clone();
            let payload = serde_json::to_string(&job)?;
            db.transaction(|tx| async move {
                tx.table("chy_jobs").where_("id", job.id.clone()).delete().await?;
                tx.table("chy_failed_jobs")
                    .insert(&serde_json::json!({"id": job.id, "queue": job.queue, "payload": payload, "failed_at": now_ms() as i64}))
                    .await?;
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
    }
}
