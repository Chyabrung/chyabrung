use super::{CacheDriver, CacheStore};
use chyabrung_core::Result;
use std::sync::Arc;
use std::time::Duration;

/// The part of a store that belongs to one tenant.
struct TenantDriver {
    inner: Arc<dyn CacheDriver>,
    prefix: String,
}

impl TenantDriver {
    fn key(&self, key: &str) -> String {
        format!("{}{key}", self.prefix)
    }
}

/// `store`, with keys of its own for the current tenant.
pub(super) fn part_of(store: CacheStore) -> CacheStore {
    if chyabrung_core::tenant::current().is_none() {
        return store;
    }
    let prefix = chyabrung_core::tenant::key("");
    // The same one for the whole request, because `memo` remembers by store.
    let name = format!("chy:tenant-store:{:p}:{prefix}", Arc::as_ptr(&store.driver) as *const ());
    let wrap = || CacheStore::custom(TenantDriver { inner: store.driver.clone(), prefix: prefix.clone() });
    chyabrung_core::extract::request_local(&name, wrap).unwrap_or_else(wrap)
}

#[async_trait::async_trait]
impl CacheDriver for TenantDriver {
    async fn get(&self, key: &str) -> Result<Option<String>> {
        self.inner.get(&self.key(key)).await
    }
    async fn put(&self, key: &str, value: String, ttl: Option<Duration>) -> Result<()> {
        self.inner.put(&self.key(key), value, ttl).await
    }
    async fn add(&self, key: &str, value: String, ttl: Option<Duration>) -> Result<bool> {
        self.inner.add(&self.key(key), value, ttl).await
    }
    async fn increment(&self, key: &str, by: i64) -> Result<Option<i64>> {
        self.inner.increment(&self.key(key), by).await
    }
    async fn touch(&self, key: &str, ttl: Duration) -> Result<bool> {
        self.inner.touch(&self.key(key), ttl).await
    }
    async fn forget(&self, key: &str) -> Result<bool> {
        self.inner.forget(&self.key(key)).await
    }
    async fn flush(&self) -> Result<()> {
        self.inner.flush().await
    }
    async fn compare_and_swap(&self, key: &str, expected: Option<&str>, value: String, ttl: Option<Duration>) -> Result<bool> {
        self.inner.compare_and_swap(&self.key(key), expected, value, ttl).await
    }
    async fn acquire_lock(&self, name: &str, owner: &str, ttl: Option<Duration>) -> Result<bool> {
        self.inner.acquire_lock(&self.key(name), owner, ttl).await
    }
    async fn release_lock(&self, name: &str, owner: &str) -> Result<bool> {
        self.inner.release_lock(&self.key(name), owner).await
    }
    async fn force_release_lock(&self, name: &str) -> Result<()> {
        self.inner.force_release_lock(&self.key(name)).await
    }
    async fn refresh_lock(&self, name: &str, owner: &str, ttl: Duration) -> Result<bool> {
        self.inner.refresh_lock(&self.key(name), owner, ttl).await
    }
    async fn lock_owner(&self, name: &str) -> Result<Option<String>> {
        self.inner.lock_owner(&self.key(name)).await
    }
    async fn prune(&self) -> Result<()> {
        self.inner.prune().await
    }
}
