//! A cache with `get` / `set` / `remember`, backed by memory or Redis.
//!
//! ```
//! # use chyabrung_db::Cache;
//! # use std::time::Duration;
//! # async fn run() -> chyabrung_core::Result<()> {
//! let cache = Cache::memory();
//! let n: i64 = cache.remember("answer", Some(Duration::from_secs(60)), || async { Ok(42) }).await?;
//! assert_eq!(n, 42);
//! # Ok(()) }
//! ```

use chyabrung_core::{Error, Result};
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A cache storage backend.
#[async_trait::async_trait]
pub trait CacheStore: Send + Sync {
    /// Get raw bytes.
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>>;
    /// Store raw bytes.
    async fn put(&self, key: &str, value: Vec<u8>, ttl: Option<Duration>) -> Result<()>;
    /// Remove a key.
    async fn forget(&self, key: &str) -> Result<()>;
    /// Atomically add to an integer.
    async fn increment(&self, key: &str, by: i64) -> Result<i64>;
}

type Entries = HashMap<String, (Vec<u8>, Option<Instant>)>;

/// An in-process cache store.
#[derive(Default)]
pub struct MemoryStore {
    map: Mutex<Entries>,
}

impl MemoryStore {
    fn lock(&self) -> std::sync::MutexGuard<'_, Entries> {
        match self.map.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        }
    }
}

#[async_trait::async_trait]
impl CacheStore for MemoryStore {
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>> {
        let mut m = self.lock();
        match m.get(key) {
            Some((_, Some(exp))) if *exp <= Instant::now() => {
                m.remove(key);
                Ok(None)
            }
            Some((v, _)) => Ok(Some(v.clone())),
            None => Ok(None),
        }
    }
    async fn put(&self, key: &str, value: Vec<u8>, ttl: Option<Duration>) -> Result<()> {
        self.lock().insert(key.to_string(), (value, ttl.map(|t| Instant::now() + t)));
        Ok(())
    }
    async fn forget(&self, key: &str) -> Result<()> {
        self.lock().remove(key);
        Ok(())
    }
    async fn increment(&self, key: &str, by: i64) -> Result<i64> {
        let mut m = self.lock();
        let now = Instant::now();
        let entry = m.entry(key.to_string()).or_insert_with(|| (b"0".to_vec(), None));
        if entry.1.map(|e| e <= now).unwrap_or(false) {
            *entry = (b"0".to_vec(), None);
        }
        let cur: i64 = std::str::from_utf8(&entry.0).ok().and_then(|s| s.parse().ok()).unwrap_or(0);
        let next = cur + by;
        entry.0 = next.to_string().into_bytes();
        Ok(next)
    }
}

/// Redis-backed store (feature `redis`).
#[cfg(feature = "redis")]
pub struct RedisStore {
    conn: redis::aio::ConnectionManager,
    prefix: String,
}

#[cfg(feature = "redis")]
fn redis_err(e: redis::RedisError) -> Error {
    Error::unavailable(format!("Redis error: {e}")).with_source(e)
}

#[cfg(feature = "redis")]
#[async_trait::async_trait]
impl CacheStore for RedisStore {
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>> {
        let mut c = self.conn.clone();
        redis::cmd("GET").arg(format!("{}{key}", self.prefix)).query_async(&mut c).await.map_err(redis_err)
    }
    async fn put(&self, key: &str, value: Vec<u8>, ttl: Option<Duration>) -> Result<()> {
        let mut c = self.conn.clone();
        let mut cmd = redis::cmd("SET");
        cmd.arg(format!("{}{key}", self.prefix)).arg(value);
        if let Some(t) = ttl {
            cmd.arg("PX").arg(t.as_millis().max(1) as u64);
        }
        cmd.query_async::<()>(&mut c).await.map_err(redis_err)
    }
    async fn forget(&self, key: &str) -> Result<()> {
        let mut c = self.conn.clone();
        redis::cmd("DEL").arg(format!("{}{key}", self.prefix)).query_async::<()>(&mut c).await.map_err(redis_err)
    }
    async fn increment(&self, key: &str, by: i64) -> Result<i64> {
        let mut c = self.conn.clone();
        redis::cmd("INCRBY").arg(format!("{}{key}", self.prefix)).arg(by).query_async(&mut c).await.map_err(redis_err)
    }
}

/// The cache handle. Cheap to clone; register with `App::state(cache)`.
#[derive(Clone)]
pub struct Cache {
    store: Arc<dyn CacheStore>,
}

impl std::fmt::Debug for Cache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cache").finish_non_exhaustive()
    }
}

impl Cache {
    /// An in-memory cache.
    pub fn memory() -> Self {
        Self { store: Arc::new(MemoryStore::default()) }
    }

    /// A cache over a custom store.
    pub fn with_store(store: impl CacheStore + 'static) -> Self {
        Self { store: Arc::new(store) }
    }

    /// Connect to Redis (`redis://host:6379`). Keys are prefixed with `prefix`.
    #[cfg(feature = "redis")]
    pub async fn redis(url: &str, prefix: &str) -> Result<Self> {
        let client = redis::Client::open(url).map_err(redis_err)?;
        let conn = redis::aio::ConnectionManager::new(client).await.map_err(redis_err)?;
        Ok(Self::with_store(RedisStore { conn, prefix: prefix.to_string() }))
    }

    /// `REDIS_URL` if set (and the `redis` feature is enabled), otherwise memory.
    pub async fn from_env() -> Result<Self> {
        chyabrung_core::config::load_dotenv();
        #[cfg(feature = "redis")]
        if let Ok(url) = std::env::var("REDIS_URL") {
            let prefix = std::env::var("CACHE_PREFIX").unwrap_or_else(|_| "chy:".into());
            return Self::redis(&url, &prefix).await;
        }
        Ok(Self::memory())
    }

    /// Get a value.
    pub async fn get<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        match self.store.get(key).await? {
            Some(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|e| Error::internal(format!("Cache value for `{key}` has an unexpected type: {e}"))),
            None => Ok(None),
        }
    }

    /// Store a value (`None` ttl = forever).
    pub async fn set<T: Serialize + ?Sized>(&self, key: &str, value: &T, ttl: Option<Duration>) -> Result<()> {
        self.store.put(key, serde_json::to_vec(value)?, ttl).await
    }

    /// Whether a key exists.
    pub async fn has(&self, key: &str) -> Result<bool> {
        Ok(self.store.get(key).await?.is_some())
    }

    /// Remove a key.
    pub async fn forget(&self, key: &str) -> Result<()> {
        self.store.forget(key).await
    }

    /// Atomically increment an integer.
    pub async fn increment(&self, key: &str, by: i64) -> Result<i64> {
        self.store.increment(key, by).await
    }

    /// Get a value, or compute, store and return it.
    pub async fn remember<T, F, Fut>(&self, key: &str, ttl: Option<Duration>, f: F) -> Result<T>
    where
        T: Serialize + DeserializeOwned,
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        if let Some(v) = self.get::<T>(key).await? {
            return Ok(v);
        }
        let v = f().await?;
        self.set(key, &v, ttl).await?;
        Ok(v)
    }

    /// Get and remove a value.
    pub async fn pull<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        let v = self.get(key).await?;
        self.forget(key).await?;
        Ok(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn memory_cache() {
        let c = Cache::memory();
        c.set("a", &vec![1, 2], None).await.unwrap();
        assert_eq!(c.get::<Vec<i32>>("a").await.unwrap(), Some(vec![1, 2]));
        let mut calls = 0;
        let v: String = c.remember("b", None, || { calls += 1; async { Ok("x".to_string()) } }).await.unwrap();
        let v2: String = c.remember("b", None, || async { Ok("y".to_string()) }).await.unwrap();
        assert_eq!((v.as_str(), v2.as_str(), calls), ("x", "x", 1));
        assert_eq!(c.increment("n", 5).await.unwrap(), 5);
        assert_eq!(c.increment("n", -2).await.unwrap(), 3);
        c.set("t", &1, Some(Duration::from_millis(10))).await.unwrap();
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(!c.has("t").await.unwrap());
        assert_eq!(c.pull::<Vec<i32>>("a").await.unwrap(), Some(vec![1, 2]));
        assert!(!c.has("a").await.unwrap());
    }
}
