use super::{env, lock_key, not_a_number, prefix, CacheDriver, CacheStore};
use chyabrung_core::{Error, Result};
use redis::aio::{ConnectionManager, ConnectionManagerConfig};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::OnceCell;

/// A cache store on a Redis or Valkey server.
///
/// ```no_run
/// # use chyabrung_db::cache::RedisStore;
/// # use chyabrung_db::CacheStore;
/// let store: CacheStore = RedisStore::new()
///     .connection("redis://127.0.0.1:6379/1")
///     .lock_connection("redis://127.0.0.1:6379/0")
///     .into();
/// ```
#[derive(Clone, Debug)]
pub struct RedisStore {
    connection: String,
    lock_connection: Option<String>,
    prefix: String,
}

fn redis_err(e: redis::RedisError) -> Error {
    Error::unavailable(format!("The Redis cache failed: {e}")).with_source(e)
}

/// The Redis server from `.env`: `REDIS_URL`, or `REDIS_HOST`, `REDIS_PORT`
/// and `REDIS_PASSWORD`.
pub(crate) fn redis_url() -> String {
    if let Some(url) = env("REDIS_URL") {
        return url;
    }
    let host = env("REDIS_HOST").unwrap_or_else(|| "127.0.0.1".into());
    let port = env("REDIS_PORT").unwrap_or_else(|| "6379".into());
    match env("REDIS_PASSWORD") {
        Some(p) => format!("redis://:{}@{host}:{port}", percent_encoding::utf8_percent_encode(&p, percent_encoding::NON_ALPHANUMERIC)),
        None => format!("redis://{host}:{port}"),
    }
}

/// `url` for messages and logs, without the user name and password.
fn without_password(url: &str) -> String {
    match (url.split_once("://"), url.rsplit_once('@')) {
        (Some((scheme, _)), Some((_, host))) => format!("{scheme}://***@{host}"),
        _ => url.to_string(),
    }
}

impl Default for RedisStore {
    fn default() -> Self {
        Self::new()
    }
}

impl RedisStore {
    /// The store described by `.env`: values on `REDIS_CACHE_CONNECTION`
    /// (a Redis URL; default the `REDIS_URL` server), locks on
    /// `REDIS_CACHE_LOCK_CONNECTION` (default the same), keys starting with
    /// `CACHE_PREFIX`.
    pub fn new() -> Self {
        chyabrung_core::config::load_dotenv();
        Self {
            connection: env("REDIS_CACHE_CONNECTION").unwrap_or_else(redis_url),
            lock_connection: env("REDIS_CACHE_LOCK_CONNECTION"),
            prefix: prefix(),
        }
    }

    /// Keep values on the server at `url` (`redis://host:6379/1`).
    pub fn connection(mut self, url: &str) -> Self {
        self.connection = url.to_string();
        self
    }

    /// Keep locks on the server at `url`.
    pub fn lock_connection(mut self, url: &str) -> Self {
        self.lock_connection = Some(url.to_string());
        self
    }

    /// Start every key with `prefix`.
    pub fn prefix(mut self, prefix: &str) -> Self {
        self.prefix = prefix.to_string();
        self
    }
}

impl From<RedisStore> for CacheStore {
    fn from(store: RedisStore) -> Self {
        let values = Arc::new(Connection::new(store.connection));
        let locks = match store.lock_connection {
            Some(url) if url != values.url => Arc::new(Connection::new(url)),
            _ => values.clone(),
        };
        CacheStore::custom(RedisDriver { values, locks, prefix: store.prefix })
    }
}

struct Connection {
    url: String,
    conn: OnceCell<ConnectionManager>,
}

impl Connection {
    fn new(url: String) -> Self {
        Self { url, conn: OnceCell::new() }
    }

    async fn get(&self) -> Result<ConnectionManager> {
        let conn = self
            .conn
            .get_or_try_init(|| async {
                let client = redis::Client::open(self.url.as_str())
                    .map_err(|e| Error::internal(format!("The Redis address `{}` is not valid: {e}", without_password(&self.url))).with_source(e))?;
                ConnectionManager::new_with_config(client, quick()).await.map_err(|e| {
                    Error::unavailable(format!("Couldn't connect to Redis at `{}`: {e}. Is it running?", without_password(&self.url))).with_source(e)
                })
            })
            .await?;
        Ok(conn.clone())
    }
}

/// Give up after some seconds when Redis does not answer. By default, the
/// client waits minutes between its tries.
fn quick() -> ConnectionManagerConfig {
    ConnectionManagerConfig::new().set_number_of_retries(2).set_max_delay(500).set_connection_timeout(Duration::from_secs(5))
}

struct RedisDriver {
    values: Arc<Connection>,
    locks: Arc<Connection>,
    prefix: String,
}

const INCREMENT: &str = "if redis.call('EXISTS', KEYS[1]) == 1 then return redis.call('INCRBY', KEYS[1], ARGV[1]) else return false end";
const RELEASE: &str = "if redis.call('GET', KEYS[1]) == ARGV[1] then return redis.call('DEL', KEYS[1]) else return 0 end";
const REFRESH: &str = "if redis.call('GET', KEYS[1]) == ARGV[1] then return redis.call('PEXPIRE', KEYS[1], ARGV[2]) else return 0 end";
const SWAP: &str = "local current = redis.call('GET', KEYS[1]) \
    if ARGV[1] == '1' then if current ~= ARGV[2] then return 0 end elseif current then return 0 end \
    if ARGV[4] == '0' then redis.call('SET', KEYS[1], ARGV[3]) else redis.call('SET', KEYS[1], ARGV[3], 'PX', ARGV[4]) end \
    return 1";

fn ms(ttl: Duration) -> u64 {
    ttl.as_millis().max(1) as u64
}

fn set_cmd(key: String, value: String, ttl: Option<Duration>, only_new: bool) -> redis::Cmd {
    let mut cmd = redis::cmd("SET");
    cmd.arg(key).arg(value);
    if only_new {
        cmd.arg("NX");
    }
    if let Some(t) = ttl {
        cmd.arg("PX").arg(ms(t));
    }
    cmd
}

impl RedisDriver {
    fn key(&self, key: &str) -> String {
        format!("{}{key}", self.prefix)
    }
}

#[async_trait::async_trait]
impl CacheDriver for RedisDriver {
    async fn get(&self, key: &str) -> Result<Option<String>> {
        let mut c = self.values.get().await?;
        redis::cmd("GET").arg(self.key(key)).query_async(&mut c).await.map_err(redis_err)
    }

    async fn put(&self, key: &str, value: String, ttl: Option<Duration>) -> Result<()> {
        let mut c = self.values.get().await?;
        set_cmd(self.key(key), value, ttl, false).query_async::<()>(&mut c).await.map_err(redis_err)
    }

    async fn add(&self, key: &str, value: String, ttl: Option<Duration>) -> Result<bool> {
        let mut c = self.values.get().await?;
        let reply: Option<String> = set_cmd(self.key(key), value, ttl, true).query_async(&mut c).await.map_err(redis_err)?;
        Ok(reply.is_some())
    }

    async fn increment(&self, key: &str, by: i64) -> Result<Option<i64>> {
        let mut c = self.values.get().await?;
        redis::cmd("EVAL").arg(INCREMENT).arg(1).arg(self.key(key)).arg(by).query_async(&mut c).await.map_err(|e| {
            if e.kind() == redis::ErrorKind::ResponseError || e.kind() == redis::ErrorKind::ExtensionError {
                not_a_number(key)
            } else {
                redis_err(e)
            }
        })
    }

    async fn touch(&self, key: &str, ttl: Duration) -> Result<bool> {
        let mut c = self.values.get().await?;
        let set: i64 = redis::cmd("PEXPIRE").arg(self.key(key)).arg(ms(ttl)).query_async(&mut c).await.map_err(redis_err)?;
        Ok(set == 1)
    }

    async fn forget(&self, key: &str) -> Result<bool> {
        let mut c = self.values.get().await?;
        let removed: i64 = redis::cmd("DEL").arg(self.key(key)).query_async(&mut c).await.map_err(redis_err)?;
        Ok(removed > 0)
    }

    async fn flush(&self) -> Result<()> {
        let mut c = self.values.get().await?;
        let pattern = format!("{}*", plain_glob(&self.prefix));
        let mut cursor: u64 = 0;
        loop {
            let (next, keys): (u64, Vec<String>) = redis::cmd("SCAN")
                .arg(cursor)
                .arg("MATCH")
                .arg(&pattern)
                .arg("COUNT")
                .arg(500)
                .query_async(&mut c)
                .await
                .map_err(redis_err)?;
            if !keys.is_empty() {
                redis::cmd("DEL").arg(&keys).query_async::<()>(&mut c).await.map_err(redis_err)?;
            }
            if next == 0 {
                return Ok(());
            }
            cursor = next;
        }
    }

    async fn compare_and_swap(&self, key: &str, expected: Option<&str>, value: String, ttl: Option<Duration>) -> Result<bool> {
        let mut c = self.values.get().await?;
        let swapped: i64 = redis::cmd("EVAL")
            .arg(SWAP)
            .arg(1)
            .arg(self.key(key))
            .arg(if expected.is_some() { "1" } else { "0" })
            .arg(expected.unwrap_or_default())
            .arg(value)
            .arg(ttl.map_or(0, ms))
            .query_async(&mut c)
            .await
            .map_err(redis_err)?;
        Ok(swapped == 1)
    }

    async fn acquire_lock(&self, name: &str, owner: &str, ttl: Option<Duration>) -> Result<bool> {
        let mut c = self.locks.get().await?;
        let reply: Option<String> =
            set_cmd(self.key(&lock_key(name)), owner.to_string(), ttl, true).query_async(&mut c).await.map_err(redis_err)?;
        Ok(reply.is_some())
    }

    async fn release_lock(&self, name: &str, owner: &str) -> Result<bool> {
        let mut c = self.locks.get().await?;
        let removed: i64 = redis::cmd("EVAL")
            .arg(RELEASE)
            .arg(1)
            .arg(self.key(&lock_key(name)))
            .arg(owner)
            .query_async(&mut c)
            .await
            .map_err(redis_err)?;
        Ok(removed > 0)
    }

    async fn force_release_lock(&self, name: &str) -> Result<()> {
        let mut c = self.locks.get().await?;
        redis::cmd("DEL").arg(self.key(&lock_key(name))).query_async::<()>(&mut c).await.map_err(redis_err)
    }

    async fn refresh_lock(&self, name: &str, owner: &str, ttl: Duration) -> Result<bool> {
        let mut c = self.locks.get().await?;
        let set: i64 = redis::cmd("EVAL")
            .arg(REFRESH)
            .arg(1)
            .arg(self.key(&lock_key(name)))
            .arg(owner)
            .arg(ms(ttl))
            .query_async(&mut c)
            .await
            .map_err(redis_err)?;
        Ok(set == 1)
    }

    async fn lock_owner(&self, name: &str) -> Result<Option<String>> {
        let mut c = self.locks.get().await?;
        redis::cmd("GET").arg(self.key(&lock_key(name))).query_async(&mut c).await.map_err(redis_err)
    }
}

/// `text` in a pattern of Redis, where `*`, `?` and `[..]` stand for other text.
fn plain_glob(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if matches!(c, '*' | '?' | '[' | ']' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod glob_tests {
    #[test]
    fn a_prefix_is_not_a_pattern() {
        assert_eq!(super::plain_glob("shop_cache:"), "shop_cache:");
        assert_eq!(super::plain_glob("a*?[b]\\"), "a\\*\\?\\[b\\]\\\\");
    }
}

#[cfg(test)]
mod tests {
    use super::{without_password, CacheStore, RedisStore};
    use std::time::Duration;

    #[tokio::test]
    async fn gives_up_soon_without_a_server() {
        // A port nobody listens on.
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let store: CacheStore = RedisStore::new().connection(&format!("redis://127.0.0.1:{port}")).into();
        let asked = tokio::time::timeout(Duration::from_secs(30), store.flush()).await.expect("an answer in time");
        assert!(asked.unwrap_err().message().contains("Is it running?"));
    }

    #[test]
    fn messages_have_no_password() {
        assert_eq!(without_password("redis://:s3cret@db:6379/1"), "redis://***@db:6379/1");
        assert_eq!(without_password("rediss://user:a@b/c@db"), "rediss://***@db");
        assert_eq!(without_password("redis://127.0.0.1:6379"), "redis://127.0.0.1:6379");
    }
}
