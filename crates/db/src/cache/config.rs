use super::{env, CacheStore, DatabaseStore};
use chyabrung_core::{Error, Result};
use std::collections::HashMap;
use std::sync::{Arc, OnceLock, RwLock};

type Factory = Arc<dyn Fn(&str) -> Result<CacheStore> + Send + Sync>;

/// How a named store is made: a ready store, a failover list of other
/// stores, or a driver added with [`CacheConfig::extend`].
#[derive(Clone)]
pub enum StoreConfig {
    /// A ready store.
    Store(CacheStore),
    /// The first of these named stores that works.
    Failover(Vec<String>),
    /// A store made by the driver added with [`CacheConfig::extend`] under this name.
    Custom(String),
}

impl StoreConfig {
    /// The first of these named stores that works: `StoreConfig::failover(["redis", "database"])`.
    pub fn failover<S: Into<String>>(names: impl IntoIterator<Item = S>) -> Self {
        Self::Failover(names.into_iter().map(Into::into).collect())
    }

    /// A store made by the driver added with [`CacheConfig::extend`] under `driver`.
    pub fn custom(driver: &str) -> Self {
        Self::Custom(driver.to_string())
    }
}

impl From<CacheStore> for StoreConfig {
    fn from(store: CacheStore) -> Self {
        Self::Store(store)
    }
}

impl From<DatabaseStore> for StoreConfig {
    fn from(store: DatabaseStore) -> Self {
        Self::Store(store.into())
    }
}

#[cfg(feature = "redis")]
impl From<super::RedisStore> for StoreConfig {
    fn from(store: super::RedisStore) -> Self {
        Self::Store(store.into())
    }
}

struct Inner {
    default: RwLock<String>,
    stores: RwLock<HashMap<String, StoreConfig>>,
    drivers: RwLock<HashMap<String, Factory>>,
    built: RwLock<HashMap<String, CacheStore>>,
}

/// The app's cache stores: which one is the default, and the named ones
/// [`Cache::store`](super::Cache::store) finds. Most apps keep it in
/// `src/config/cache.rs`:
///
/// ```no_run
/// # use chyabrung_db::cache::{CacheConfig, DatabaseStore, StoreConfig};
/// pub fn cache() -> CacheConfig {
///     CacheConfig::from_env()
///         .add_store("reports", DatabaseStore::new().table("report_cache"))
///         .add_store("fast", StoreConfig::failover(["redis", "database"]))
/// }
/// ```
///
/// and register it with `App::new().state(config::cache())`. Outside a
/// request (jobs, scripts) the one set with [`CacheConfig::install`] is
/// used, or else [`CacheConfig::from_env`].
#[derive(Clone)]
pub struct CacheConfig {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for CacheConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CacheConfig").field("default", &*self.inner.default.read().unwrap_or_else(|e| e.into_inner())).finish()
    }
}

static INSTALLED: RwLock<Option<CacheConfig>> = RwLock::new(None);

fn from_env_config() -> &'static CacheConfig {
    static CONFIG: OnceLock<CacheConfig> = OnceLock::new();
    CONFIG.get_or_init(CacheConfig::from_env)
}

const BUILT_IN: &str = "memory, file, database, redis, memcached, failover or null";

impl CacheConfig {
    /// The stores described by `.env`, with `CACHE_STORE` (default
    /// `memory`) as the default.
    pub fn from_env() -> Self {
        chyabrung_core::config::load_dotenv();
        Self {
            inner: Arc::new(Inner {
                default: RwLock::new(env("CACHE_STORE").unwrap_or_else(|| "memory".into())),
                stores: RwLock::default(),
                drivers: RwLock::default(),
                built: RwLock::default(),
            }),
        }
    }

    /// Use the store `name` when none is named.
    pub fn with_default(self, name: &str) -> Self {
        *self.inner.default.write().unwrap_or_else(|e| e.into_inner()) = name.to_string();
        self.inner.built.write().unwrap_or_else(|e| e.into_inner()).clear();
        self
    }

    /// Add a named store, or replace a built-in one.
    pub fn add_store(self, name: &str, store: impl Into<StoreConfig>) -> Self {
        self.inner.stores.write().unwrap_or_else(|e| e.into_inner()).insert(name.to_string(), store.into());
        self.inner.built.write().unwrap_or_else(|e| e.into_inner()).clear();
        self
    }

    /// Add a kind of store. `make` gets the store's name and returns it.
    /// Use it for stores declared with [`StoreConfig::custom`], or with its
    /// name as `CACHE_STORE`.
    pub fn extend(self, driver: &str, make: impl Fn(&str) -> Result<CacheStore> + Send + Sync + 'static) -> Self {
        self.inner.drivers.write().unwrap_or_else(|e| e.into_inner()).insert(driver.to_string(), Arc::new(make));
        self.inner.built.write().unwrap_or_else(|e| e.into_inner()).clear();
        self
    }

    /// Use this configuration everywhere a request doesn't bring its own
    /// (background jobs, scripts, `chy` commands run in the app).
    pub fn install(self) {
        *INSTALLED.write().unwrap_or_else(|e| e.into_inner()) = Some(self);
    }

    /// The configuration in use: the one registered with `App::state`
    /// on the app handling the current request, else the
    /// [installed](CacheConfig::install) one, else [`CacheConfig::from_env`].
    pub fn current() -> CacheConfig {
        if let Some(c) = chyabrung_core::extract::current_state::<CacheConfig>() {
            return c;
        }
        if let Some(c) = INSTALLED.read().unwrap_or_else(|e| e.into_inner()).clone() {
            return c;
        }
        from_env_config().clone()
    }

    /// The default store.
    pub fn default_store(&self) -> Result<CacheStore> {
        let name = self.inner.default.read().unwrap_or_else(|e| e.into_inner()).clone();
        self.store(&name)
    }

    /// The store named `name`. Each store is made once and then shared.
    pub fn store(&self, name: &str) -> Result<CacheStore> {
        self.resolve(name, 0)
    }

    fn resolve(&self, name: &str, depth: usize) -> Result<CacheStore> {
        if depth > 8 {
            return Err(Error::internal(format!("The cache store `{name}` fails over to itself")));
        }
        if let Some(s) = self.inner.built.read().unwrap_or_else(|e| e.into_inner()).get(name) {
            return Ok(s.clone());
        }
        let declared = self.inner.stores.read().unwrap_or_else(|e| e.into_inner()).get(name).cloned();
        let store = match declared {
            Some(StoreConfig::Store(s)) => s,
            Some(StoreConfig::Failover(names)) => self.failover(&names, depth)?,
            Some(StoreConfig::Custom(driver)) => self.make_custom(&driver, name)?,
            None => match self.driver(name) {
                Some(make) => make(name)?,
                None => self.built_in(name, depth)?,
            },
        };
        let mut built = self.inner.built.write().unwrap_or_else(|e| e.into_inner());
        Ok(built.entry(name.to_string()).or_insert(store).clone())
    }

    fn driver(&self, name: &str) -> Option<Factory> {
        self.inner.drivers.read().unwrap_or_else(|e| e.into_inner()).get(name).cloned()
    }

    fn make_custom(&self, driver: &str, name: &str) -> Result<CacheStore> {
        match self.driver(driver) {
            Some(make) => make(name),
            None => Err(Error::internal(format!(
                "The cache store `{name}` uses the driver `{driver}`, which isn't added: call `.extend(\"{driver}\", ...)` on your CacheConfig"
            ))),
        }
    }

    fn failover(&self, names: &[String], depth: usize) -> Result<CacheStore> {
        let mut stores = Vec::new();
        for n in names {
            stores.push(self.resolve(n, depth + 1)?);
        }
        Ok(CacheStore::failover(stores))
    }

    fn built_in(&self, name: &str, depth: usize) -> Result<CacheStore> {
        Ok(match name {
            "memory" => CacheStore::memory(),
            "file" => CacheStore::file(env("CACHE_PATH").unwrap_or_else(|| "storage/cache".into())),
            "database" => DatabaseStore::new().into(),
            #[cfg(feature = "redis")]
            "redis" => super::RedisStore::new().into(),
            #[cfg(not(feature = "redis"))]
            "redis" => return Err(Error::internal("The Redis cache needs the `redis` feature: run `chy add redis`")),
            "memcached" => {
                let host = env("MEMCACHED_HOST").unwrap_or_else(|| "127.0.0.1".into());
                let port = env("MEMCACHED_PORT").unwrap_or_else(|| "11211".into());
                CacheStore::memcached(&format!("{host}:{port}"))
            }
            "failover" => {
                let list = env("CACHE_FAILOVER").unwrap_or_else(|| "database,memory".into());
                let names: Vec<String> =
                    list.split(',').map(str::trim).filter(|n| !n.is_empty() && *n != "failover").map(String::from).collect();
                self.failover(&names, depth)?
            }
            "null" => CacheStore::null(),
            other => {
                return Err(Error::internal(format!(
                    "There is no cache store named `{other}`. Use {BUILT_IN}, or add your own with `CacheConfig::add_store`"
                )))
            }
        })
    }
}
