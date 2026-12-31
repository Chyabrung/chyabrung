//! The cache: keep values for a while so the app doesn't compute or fetch
//! them again.
//!
//! ```no_run
//! # use chyabrung_db::Cache;
//! # use chyabrung_core::duration::DurationExt;
//! # async fn run() -> chyabrung_core::Result<()> {
//! Cache::put("greeting", "hello", 10.minutes()).await?;
//! let greeting: Option<String> = Cache::get("greeting").await?;
//!
//! let total: i64 = Cache::remember("posts:total", 1.hours(), || async {
//!     Ok(42)
//! })
//! .await?;
//! # Ok(()) }
//! ```
//!
//! Where values are kept is set with `CACHE_STORE` in `.env`:
//!
//! | `CACHE_STORE` | where | settings |
//! |---|---|---|
//! | `memory` (default) | this process's memory | |
//! | `file` | files in a folder | `CACHE_PATH` (default `storage/cache`) |
//! | `database` | the `cache` and `cache_locks` tables (made by [`tables!`]) | `DB_CACHE_CONNECTION`, `DB_CACHE_TABLE`, `DB_CACHE_LOCK_CONNECTION`, `DB_CACHE_LOCK_TABLE` |
//! | `redis` | a Redis or Valkey server (feature `redis`) | `REDIS_URL` (or `REDIS_HOST`, `REDIS_PORT`, `REDIS_PASSWORD`), `REDIS_CACHE_CONNECTION`, `REDIS_CACHE_LOCK_CONNECTION` |
//! | `memcached` | a Memcached server | `MEMCACHED_HOST`, `MEMCACHED_PORT` |
//! | `failover` | the first of several stores that works | `CACHE_FAILOVER` (default `database,memory`) |
//! | `null` | nowhere: every read misses | |
//!
//! Redis and Memcached keys start with `CACHE_PREFIX` (default: the app
//! name, like `my_app_cache:`), so apps can share a server.
//!
//! Every value is stored as JSON, so anything with `Serialize` and
//! `Deserialize` can be cached.

use chyabrung_core::duration::Lifetime;
use chyabrung_core::{Error, Result};
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

mod config;
mod database;
mod failover;
mod file;
mod lock;
mod memcached;
mod memo;
mod memory;
mod null;
mod rate;
#[cfg(feature = "redis")]
pub(crate) mod redis;

pub use config::{CacheConfig, StoreConfig};
pub use database::{create_tables, drop_tables, DatabaseStore};
pub use lock::{Lock, LockTimeout};
#[cfg(feature = "redis")]
pub use redis::RedisStore;

/// Migration functions that create (`up`) and drop (`down`) the database
/// cache tables. A migration file holds just this line:
///
/// ```ignore
/// chyabrung::db::cache::tables!();
/// ```
pub use crate::__cache_tables as tables;

#[doc(hidden)]
#[macro_export]
macro_rules! __cache_tables {
    () => {
        pub fn up(schema: &mut $crate::Schema) {
            $crate::cache::create_tables(schema)
        }

        pub fn down(schema: &mut $crate::Schema) {
            $crate::cache::drop_tables(schema)
        }
    };
}

pub(crate) const LOG: &str = "chyabrung::cache";

tokio::task_local! {
    static SCOPED_STORE: CacheStore;
}

/// Where a [`CacheStore`] keeps its values. Implement it to add your own
/// kind of store, then use it with [`CacheStore::custom`].
///
/// Values are JSON text. A `ttl` of `None` means the value never expires.
/// Expiry follows the [app clock](chyabrung_core::clock).
///
/// The lock methods and [`compare_and_swap`](CacheDriver::compare_and_swap)
/// have default versions built on the others. Override them when your
/// storage can do them in one atomic step.
#[async_trait::async_trait]
pub trait CacheDriver: Send + Sync + 'static {
    /// The value, if it is there and has not expired.
    async fn get(&self, key: &str) -> Result<Option<String>>;
    /// Store a value, replacing any old one.
    async fn put(&self, key: &str, value: String, ttl: Option<Duration>) -> Result<()>;
    /// Store a value only if the key is missing. Returns whether it was
    /// stored. This must be atomic.
    async fn add(&self, key: &str, value: String, ttl: Option<Duration>) -> Result<bool>;
    /// Add `by` to a whole number, keeping its expiry, and return the
    /// result. `None` if the key is missing. This must be atomic: shared
    /// rate limits count with it.
    async fn increment(&self, key: &str, by: i64) -> Result<Option<i64>>;
    /// Give a key a new lifetime. Returns whether the key was there.
    async fn touch(&self, key: &str, ttl: Duration) -> Result<bool>;
    /// Remove a key. Returns whether it was there.
    async fn forget(&self, key: &str) -> Result<bool>;
    /// Remove every key.
    async fn flush(&self) -> Result<()>;

    /// Store `value` only if the key currently holds `expected` (`None`:
    /// only if it is missing). Returns whether it was stored.
    async fn compare_and_swap(&self, key: &str, expected: Option<&str>, value: String, ttl: Option<Duration>) -> Result<bool> {
        let _ = (key, expected, value, ttl);
        Err(Error::internal("This cache store can't compare and swap values"))
    }

    /// Take the lock `name` for `owner` if nobody holds it.
    async fn acquire_lock(&self, name: &str, owner: &str, ttl: Option<Duration>) -> Result<bool> {
        self.add(&lock_key(name), owner.to_string(), ttl).await
    }

    /// Release the lock `name` if `owner` holds it.
    async fn release_lock(&self, name: &str, owner: &str) -> Result<bool> {
        if self.lock_owner(name).await?.as_deref() != Some(owner) {
            return Ok(false);
        }
        self.forget(&lock_key(name)).await
    }

    /// Release the lock `name` whoever holds it.
    async fn force_release_lock(&self, name: &str) -> Result<()> {
        self.forget(&lock_key(name)).await.map(|_| ())
    }

    /// Hold the lock `name` for `ttl` from now, if `owner` holds it.
    async fn refresh_lock(&self, name: &str, owner: &str, ttl: Duration) -> Result<bool> {
        if self.lock_owner(name).await?.as_deref() != Some(owner) {
            return Ok(false);
        }
        self.touch(&lock_key(name), ttl).await
    }

    /// Who holds the lock `name`, if anyone.
    async fn lock_owner(&self, name: &str) -> Result<Option<String>> {
        self.get(&lock_key(name)).await
    }

    /// Remove expired values now (most stores drop them on their own).
    async fn prune(&self) -> Result<()> {
        Ok(())
    }
}

/// The key the default lock methods keep the lock `name` under.
pub fn lock_key(name: &str) -> String {
    format!("chy:lock:{name}")
}

/// The cache, used from anywhere: a handler, a job, a test.
///
/// It uses the app's [default store](CacheStore::current). Use
/// [`Cache::store`] for another one.
pub struct Cache;

/// One place to keep cached values: memory, files, a database table,
/// Redis or Memcached.
///
/// Most apps only use [`Cache`]. Make a store yourself to pick one in code:
///
/// ```no_run
/// # use chyabrung_db::CacheStore;
/// # use chyabrung_core::duration::DurationExt;
/// # async fn run() -> chyabrung_core::Result<()> {
/// let reports = CacheStore::file("storage/reports");
/// reports.put("monthly", vec![1, 2, 3], 1.days()).await?;
/// # Ok(()) }
/// ```
#[derive(Clone)]
pub struct CacheStore {
    pub(crate) driver: Arc<dyn CacheDriver>,
}

impl std::fmt::Debug for CacheStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CacheStore").finish_non_exhaustive()
    }
}

pub(crate) fn now_ms() -> i64 {
    chyabrung_core::clock::now_ms()
}

pub(crate) fn expires_at(ttl: Option<Duration>) -> Option<i64> {
    ttl.map(|t| now_ms().saturating_add(t.as_millis().max(1) as i64))
}

pub(crate) fn env(key: &str) -> Option<String> {
    chyabrung_core::config::env_value(key)
}

fn encode(value: &impl Serialize) -> Result<String> {
    Ok(serde_json::to_string(value)?)
}

fn decode<T: DeserializeOwned>(key: &str, raw: &str) -> Result<T> {
    serde_json::from_str(raw).map_err(|e| {
        Error::internal(format!(
            "The cached value for `{key}` doesn't fit the type you asked for ({e}). Read it as the type it was stored with, or forget the key"
        ))
    })
}

pub(crate) fn not_a_number(key: &str) -> Error {
    Error::internal(format!("The cached value for `{key}` is not a whole number, so it can't be incremented"))
}

pub(crate) fn prefix() -> String {
    if let Some(p) = env("CACHE_PREFIX") {
        return p;
    }
    let app = env("APP_NAME").unwrap_or_else(|| "chyabrung".into());
    let mut slug = String::new();
    for c in app.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.ends_with('_') {
            slug.push('_');
        }
    }
    let slug = slug.trim_matches('_');
    format!("{}_cache:", if slug.is_empty() { "chyabrung" } else { slug })
}

pub(crate) fn random_token() -> String {
    use rand::Rng;
    rand::thread_rng().sample_iter(&rand::distributions::Alphanumeric).take(24).map(char::from).collect()
}

pub(crate) fn scoped_store() -> Option<CacheStore> {
    SCOPED_STORE.try_with(CacheStore::clone).ok()
}

impl CacheStore {
    /// Values in this process's memory. Fast, but gone when the app stops,
    /// and not shared between processes.
    pub fn memory() -> Self {
        Self::custom(memory::MemoryDriver::default())
    }

    /// Values in files under `dir`, kept across restarts.
    pub fn file(dir: impl Into<PathBuf>) -> Self {
        Self::custom(file::FileDriver::new(dir.into()))
    }

    /// Values on a Memcached server (`127.0.0.1:11211`). It connects on first use.
    pub fn memcached(address: &str) -> Self {
        Self::custom(memcached::MemcachedDriver::new(address, prefix()))
    }

    /// Use the first store that works: when one fails (its server is down),
    /// the next one is tried. Locks always use the first store.
    pub fn failover(stores: impl IntoIterator<Item = CacheStore>) -> Self {
        Self::custom(failover::FailoverDriver::new(stores.into_iter().map(|s| s.driver).collect()))
    }

    /// A store that keeps nothing: every read misses and locks are always
    /// granted. Handy to turn caching off.
    pub fn null() -> Self {
        Self::custom(null::NullDriver)
    }

    /// A store that keeps values with your own [`CacheDriver`].
    pub fn custom(driver: impl CacheDriver) -> Self {
        Self { driver: Arc::new(driver) }
    }

    /// The store [`Cache`] uses:
    ///
    /// 1. inside [`CacheStore::scope`] (and every `#[chyabrung::test]`), that store;
    /// 2. in a request, the `CacheStore` registered with `App::state(store)`;
    /// 3. otherwise the default store of the [`CacheConfig`] in use: the one
    ///    named by `CACHE_STORE` in `.env` (default `memory`).
    pub fn current() -> Result<Self> {
        if let Some(s) = scoped_store() {
            return Ok(s);
        }
        if let Some(s) = chyabrung_core::extract::current_state::<CacheStore>() {
            return Ok(s);
        }
        CacheConfig::current().default_store()
    }

    /// Run `fut` with this as the [current](CacheStore::current) store.
    pub async fn scope<F: Future>(&self, fut: F) -> F::Output {
        SCOPED_STORE.scope(self.clone(), fut).await
    }

    /// This store, with every value it reads kept in memory for the rest
    /// of the current request, so reading a key twice asks the store once.
    /// Writes through it update what it remembers. Outside a request it
    /// remembers for as long as you keep the returned store.
    pub fn memo(&self) -> CacheStore {
        let key = format!("chy:memo:{:p}", Arc::as_ptr(&self.driver) as *const ());
        let wrap = || CacheStore::custom(memo::MemoDriver::new(self.driver.clone()));
        chyabrung_core::extract::request_local(&key, wrap).unwrap_or_else(wrap)
    }

    /// The value, or `None` if it is missing or has expired.
    pub async fn get<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        match self.driver.get(key).await? {
            Some(raw) => {
                tracing::debug!(target: LOG, key, "cache hit");
                decode(key, &raw).map(Some)
            }
            None => {
                tracing::debug!(target: LOG, key, "cache missed");
                Ok(None)
            }
        }
    }

    /// The value, or `default` if it is missing.
    pub async fn get_or<T: DeserializeOwned>(&self, key: &str, default: T) -> Result<T> {
        Ok(self.get(key).await?.unwrap_or(default))
    }

    /// Whether the key holds a value.
    pub async fn has(&self, key: &str) -> Result<bool> {
        Ok(self.driver.get(key).await?.is_some())
    }

    /// Whether the key is missing.
    pub async fn missing(&self, key: &str) -> Result<bool> {
        Ok(!self.has(key).await?)
    }

    /// Several values at once, in the order of `keys`.
    pub async fn many<T: DeserializeOwned, K: AsRef<str>>(&self, keys: impl IntoIterator<Item = K>) -> Result<Vec<Option<T>>> {
        let mut out = Vec::new();
        for key in keys {
            out.push(self.get(key.as_ref()).await?);
        }
        Ok(out)
    }

    /// The value, removed from the cache. When several ask at once, only one
    /// gets it.
    pub async fn pull<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        let value = self.get(key).await?;
        if value.is_some() && self.driver.forget(key).await? {
            return Ok(value);
        }
        Ok(None)
    }

    /// Keep a value for `ttl` (`10.minutes()`, `1.month()`) or until a moment
    /// (`now().end_of_day()?`). A zero `ttl` removes the key.
    pub async fn put(&self, key: &str, value: impl Serialize, ttl: impl Lifetime) -> Result<()> {
        let ttl = ttl.time_left();
        if ttl.is_zero() {
            self.driver.forget(key).await?;
            return Ok(());
        }
        self.driver.put(key, encode(&value)?, Some(ttl)).await?;
        tracing::debug!(target: LOG, key, "cache key written");
        Ok(())
    }

    /// Keep a value until it is forgotten.
    pub async fn forever(&self, key: &str, value: impl Serialize) -> Result<()> {
        self.driver.put(key, encode(&value)?, None).await?;
        tracing::debug!(target: LOG, key, "cache key written");
        Ok(())
    }

    /// Keep a value only if the key is missing. Returns whether it was kept.
    /// Two requests doing this at once never both succeed.
    pub async fn add(&self, key: &str, value: impl Serialize, ttl: impl Lifetime) -> Result<bool> {
        let ttl = ttl.time_left();
        if ttl.is_zero() {
            return Ok(false);
        }
        self.driver.add(key, encode(&value)?, Some(ttl)).await
    }

    /// Keep several values for `ttl`.
    pub async fn put_many<K: AsRef<str>, V: Serialize>(&self, items: impl IntoIterator<Item = (K, V)>, ttl: impl Lifetime) -> Result<()> {
        let ttl = ttl.time_left();
        for (key, value) in items {
            self.put(key.as_ref(), value, ttl).await?;
        }
        Ok(())
    }

    /// Keep a value for `ttl` from now, without changing it. Returns whether
    /// the key was there.
    pub async fn touch(&self, key: &str, ttl: impl Lifetime) -> Result<bool> {
        let ttl = ttl.time_left();
        if ttl.is_zero() {
            return self.driver.forget(key).await;
        }
        self.driver.touch(key, ttl).await
    }

    /// Add `by` to a counter and return the new number, keeping the
    /// counter's lifetime. `None` if there is no such counter: start one with
    /// [`put`](Self::put) or use [`increment_or_add`](Self::increment_or_add).
    pub async fn increment(&self, key: &str, by: i64) -> Result<Option<i64>> {
        self.driver.increment(key, by).await
    }

    /// Take `by` from a counter and return the new number. `None` if there
    /// is no such counter.
    pub async fn decrement(&self, key: &str, by: i64) -> Result<Option<i64>> {
        self.driver.increment(key, by.saturating_neg()).await
    }

    /// Add `by` to a counter, starting it (at `by`, for `ttl`) if it is
    /// missing, and return the new number: the building block of rate
    /// limits (`Cache::increment_or_add("hits:ip", 1, 1.minutes())`).
    pub async fn increment_or_add(&self, key: &str, by: i64, ttl: impl Lifetime) -> Result<i64> {
        let ttl = Some(ttl.time_left().max(Duration::from_millis(1)));
        for _ in 0..10 {
            if self.driver.add(key, by.to_string(), ttl).await? {
                return Ok(by);
            }
            if let Some(n) = self.driver.increment(key, by).await? {
                return Ok(n);
            }
        }
        Err(Error::unavailable(format!("The counter `{key}` keeps expiring while it is updated; try again")))
    }

    /// Store `value` only if the key holds `expected` right now (`None`:
    /// only if it is missing). Returns whether it was stored.
    pub async fn compare_and_swap<E: Serialize, V: Serialize>(
        &self,
        key: &str,
        expected: Option<E>,
        value: V,
        ttl: impl Lifetime,
    ) -> Result<bool> {
        let ttl = ttl.time_left();
        let expected = expected.map(|e| encode(&e)).transpose()?;
        let ttl = (!ttl.is_zero()).then_some(ttl);
        self.driver.compare_and_swap(key, expected.as_deref(), encode(&value)?, ttl).await
    }

    /// The value, or else run `compute`, keep its result for `ttl` and return it.
    ///
    /// ```no_run
    /// # use chyabrung_db::Cache;
    /// # use chyabrung_core::duration::DurationExt;
    /// # async fn run() -> chyabrung_core::Result<()> {
    /// let names: Vec<String> = Cache::remember("users:names", 10.minutes(), || async {
    ///     Ok(vec!["Ann".to_string()])
    /// })
    /// .await?;
    /// # Ok(()) }
    /// ```
    ///
    /// When `compute` fails, its error is returned and nothing is kept.
    pub async fn remember<T, F, Fut>(&self, key: &str, ttl: impl Lifetime, compute: F) -> Result<T>
    where
        T: Serialize + DeserializeOwned,
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        let ttl = ttl.time_left();
        if let Some(v) = self.get(key).await? {
            return Ok(v);
        }
        let v = compute().await?;
        self.put(key, &v, ttl).await?;
        Ok(v)
    }

    /// Like [`remember`](Self::remember), kept until it is forgotten.
    pub async fn remember_forever<T, F, Fut>(&self, key: &str, compute: F) -> Result<T>
    where
        T: Serialize + DeserializeOwned,
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        if let Some(v) = self.get(key).await? {
            return Ok(v);
        }
        let v = compute().await?;
        self.forever(key, &v).await?;
        Ok(v)
    }

    /// Like [`remember`](Self::remember), but nobody waits for a refresh:
    /// the value is fresh for `fresh`; after that, until `expire`, the old
    /// value is returned at once while a new one is computed in the
    /// background. After `expire` it is computed while the caller waits.
    ///
    /// ```no_run
    /// # use chyabrung_db::Cache;
    /// # use chyabrung_core::duration::DurationExt;
    /// # async fn run() -> chyabrung_core::Result<()> {
    /// let count: i64 = Cache::flexible("posts:count", 5.minutes(), 10.minutes(), || async {
    ///     Ok(42)
    /// })
    /// .await?;
    /// # Ok(()) }
    /// ```
    pub async fn flexible<T, F, Fut>(&self, key: &str, fresh: impl Lifetime, expire: impl Lifetime, compute: F) -> Result<T>
    where
        T: Serialize + DeserializeOwned + Send + 'static,
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = Result<T>> + Send + 'static,
    {
        let (fresh, expire) = (fresh.time_left(), expire.time_left());
        let expire = expire.max(fresh);
        let value: Option<T> = self.get(key).await?;
        let fresh_until: Option<i64> = self.get(&format!("chy:flexible:{key}")).await?;
        match (value, fresh_until) {
            (Some(v), Some(until)) if now_ms() < until => Ok(v),
            (Some(v), _) => {
                let lock = format!("chy:flexible:{key}");
                let owner = random_token();
                if self.driver.acquire_lock(&lock, &owner, Some(Duration::from_secs(60))).await? {
                    let store = self.clone();
                    let key = key.to_string();
                    crate::task::spawn(async move {
                        let refreshed = match compute().await {
                            Ok(v) => match encode(&v) {
                                Ok(raw) => store.write_flexible(&key, raw, fresh, expire).await,
                                Err(e) => Err(e),
                            },
                            Err(e) => Err(e),
                        };
                        if let Err(e) = refreshed {
                            tracing::warn!(target: LOG, key, "refreshing a cached value failed: {}", e.message());
                        }
                        let _ = store.driver.release_lock(&lock, &owner).await;
                    });
                }
                Ok(v)
            }
            (None, _) => {
                let v = compute().await?;
                self.write_flexible(key, encode(&v)?, fresh, expire).await?;
                Ok(v)
            }
        }
    }

    async fn write_flexible(&self, key: &str, raw: String, fresh: Duration, expire: Duration) -> Result<()> {
        let expire = expire.max(Duration::from_millis(1));
        self.driver.put(key, raw, Some(expire)).await?;
        let until = now_ms().saturating_add(fresh.as_millis() as i64);
        self.driver.put(&format!("chy:flexible:{key}"), until.to_string(), Some(expire)).await
    }

    /// Remove a key. Returns whether it was there.
    pub async fn forget(&self, key: &str) -> Result<bool> {
        let removed = self.driver.forget(key).await?;
        tracing::debug!(target: LOG, key, "cache key forgotten");
        Ok(removed)
    }

    /// Remove every value in this store.
    pub async fn flush(&self) -> Result<()> {
        self.driver.flush().await?;
        tracing::debug!(target: LOG, "cache flushed");
        Ok(())
    }

    /// Remove expired values now. The database store also does this about
    /// once an hour on its own; other stores drop them by themselves.
    pub async fn prune(&self) -> Result<()> {
        self.driver.prune().await
    }

    /// A lock named `name`, held for at most `ttl` once acquired. Only one
    /// holder at a time, across every process that shares this store.
    pub fn lock(&self, name: &str, ttl: impl Lifetime) -> Lock {
        Lock::new(self.clone(), name, ttl.time_left(), random_token())
    }

    /// A lock acquired elsewhere (another request, a job), from its
    /// [`owner`](Lock::owner), so it can be released here.
    pub fn restore_lock(&self, name: &str, owner: &str) -> Lock {
        Lock::new(self.clone(), name, Duration::ZERO, owner.to_string())
    }
}

impl Cache {
    /// Another store than the default, by name: one of `memory`, `file`,
    /// `database`, `redis`, `memcached`, `failover`, `null`, or a name
    /// added in your [`CacheConfig`].
    ///
    /// ```no_run
    /// # use chyabrung_db::Cache;
    /// # use chyabrung_core::duration::DurationExt;
    /// # async fn run() -> chyabrung_core::Result<()> {
    /// Cache::store("redis")?.put("visits", 1, 1.days()).await?;
    /// # Ok(()) }
    /// ```
    pub fn store(name: &str) -> Result<CacheStore> {
        CacheConfig::current().store(name)
    }

    /// The default store, remembering what it reads for the rest of the
    /// request (see [`CacheStore::memo`]).
    pub fn memo() -> Result<CacheStore> {
        Ok(CacheStore::current()?.memo())
    }

    /// The value, or `None` if it is missing or has expired:
    /// `let name: Option<String> = Cache::get("user:42:name").await?;`
    pub async fn get<T: DeserializeOwned>(key: &str) -> Result<Option<T>> {
        CacheStore::current()?.get(key).await
    }

    /// The value, or `default` if it is missing.
    pub async fn get_or<T: DeserializeOwned>(key: &str, default: T) -> Result<T> {
        CacheStore::current()?.get_or(key, default).await
    }

    /// Whether the key holds a value.
    pub async fn has(key: &str) -> Result<bool> {
        CacheStore::current()?.has(key).await
    }

    /// Whether the key is missing.
    pub async fn missing(key: &str) -> Result<bool> {
        CacheStore::current()?.missing(key).await
    }

    /// Several values at once, in the order of `keys`.
    pub async fn many<T: DeserializeOwned, K: AsRef<str>>(keys: impl IntoIterator<Item = K>) -> Result<Vec<Option<T>>> {
        CacheStore::current()?.many(keys).await
    }

    /// The value, removed from the cache.
    pub async fn pull<T: DeserializeOwned>(key: &str) -> Result<Option<T>> {
        CacheStore::current()?.pull(key).await
    }

    /// Keep a value for `ttl`: `Cache::put("user:42:name", "Ann", 10.minutes()).await?`.
    pub async fn put(key: &str, value: impl Serialize, ttl: impl Lifetime) -> Result<()> {
        CacheStore::current()?.put(key, value, ttl).await
    }

    /// Keep a value until it is forgotten.
    pub async fn forever(key: &str, value: impl Serialize) -> Result<()> {
        CacheStore::current()?.forever(key, value).await
    }

    /// Keep a value only if the key is missing. Returns whether it was kept.
    pub async fn add(key: &str, value: impl Serialize, ttl: impl Lifetime) -> Result<bool> {
        CacheStore::current()?.add(key, value, ttl).await
    }

    /// Keep several values for `ttl`.
    pub async fn put_many<K: AsRef<str>, V: Serialize>(items: impl IntoIterator<Item = (K, V)>, ttl: impl Lifetime) -> Result<()> {
        CacheStore::current()?.put_many(items, ttl).await
    }

    /// Keep a value for `ttl` from now, without changing it.
    pub async fn touch(key: &str, ttl: impl Lifetime) -> Result<bool> {
        CacheStore::current()?.touch(key, ttl).await
    }

    /// Add `by` to a counter and return the new number; `None` if there is
    /// no such counter.
    pub async fn increment(key: &str, by: i64) -> Result<Option<i64>> {
        CacheStore::current()?.increment(key, by).await
    }

    /// Take `by` from a counter and return the new number; `None` if there
    /// is no such counter.
    pub async fn decrement(key: &str, by: i64) -> Result<Option<i64>> {
        CacheStore::current()?.decrement(key, by).await
    }

    /// Add `by` to a counter, starting it for `ttl` if it is missing.
    pub async fn increment_or_add(key: &str, by: i64, ttl: impl Lifetime) -> Result<i64> {
        CacheStore::current()?.increment_or_add(key, by, ttl).await
    }

    /// Store `value` only if the key holds `expected` right now.
    pub async fn compare_and_swap<E: Serialize, V: Serialize>(key: &str, expected: Option<E>, value: V, ttl: impl Lifetime) -> Result<bool> {
        CacheStore::current()?.compare_and_swap(key, expected, value, ttl).await
    }

    /// The value, or else run `compute`, keep its result for `ttl` and return it.
    pub async fn remember<T, F, Fut>(key: &str, ttl: impl Lifetime, compute: F) -> Result<T>
    where
        T: Serialize + DeserializeOwned,
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        CacheStore::current()?.remember(key, ttl, compute).await
    }

    /// Like [`Cache::remember`], kept until it is forgotten.
    pub async fn remember_forever<T, F, Fut>(key: &str, compute: F) -> Result<T>
    where
        T: Serialize + DeserializeOwned,
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        CacheStore::current()?.remember_forever(key, compute).await
    }

    /// Fresh for `fresh`; until `expire` the old value is served while a new
    /// one is computed in the background (see [`CacheStore::flexible`]).
    pub async fn flexible<T, F, Fut>(key: &str, fresh: impl Lifetime, expire: impl Lifetime, compute: F) -> Result<T>
    where
        T: Serialize + DeserializeOwned + Send + 'static,
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = Result<T>> + Send + 'static,
    {
        CacheStore::current()?.flexible(key, fresh, expire, compute).await
    }

    /// Remove a key. Returns whether it was there.
    pub async fn forget(key: &str) -> Result<bool> {
        CacheStore::current()?.forget(key).await
    }

    /// Remove every value in the default store.
    pub async fn flush() -> Result<()> {
        CacheStore::current()?.flush().await
    }

    /// Remove expired values from the default store now.
    pub async fn prune() -> Result<()> {
        CacheStore::current()?.prune().await
    }

    /// A lock named `name`, held for at most `ttl` once acquired:
    ///
    /// ```no_run
    /// # use chyabrung_db::Cache;
    /// # use chyabrung_core::duration::DurationExt;
    /// # async fn run() -> chyabrung_core::Result<()> {
    /// let done = Cache::lock("reports:monthly", 10.seconds())?
    ///     .get(|| async { Ok("built") })
    ///     .await?;
    /// # Ok(()) }
    /// ```
    pub fn lock(name: &str, ttl: impl Lifetime) -> Result<Lock> {
        Ok(CacheStore::current()?.lock(name, ttl))
    }

    /// A lock acquired elsewhere, from its [`owner`](Lock::owner).
    pub fn restore_lock(name: &str, owner: &str) -> Result<Lock> {
        Ok(CacheStore::current()?.restore_lock(name, owner))
    }
}

#[cfg(test)]
mod tests;
