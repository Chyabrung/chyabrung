use super::{CacheDriver, LOG};
use chyabrung_core::{Error, Result};
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

pub(super) struct FailoverDriver {
    stores: Vec<Arc<dyn CacheDriver>>,
}

impl FailoverDriver {
    pub(super) fn new(stores: Vec<Arc<dyn CacheDriver>>) -> Self {
        Self { stores }
    }

    fn first(&self) -> Result<&Arc<dyn CacheDriver>> {
        self.stores.first().ok_or_else(|| Error::internal("The failover cache has no stores to use"))
    }

    async fn first_working<'a, T, F, Fut>(&'a self, op: F) -> Result<T>
    where
        F: Fn(&'a Arc<dyn CacheDriver>) -> Fut,
        Fut: Future<Output = Result<T>> + 'a,
    {
        let mut last = None;
        for (i, store) in self.stores.iter().enumerate() {
            match op(store).await {
                Ok(v) => return Ok(v),
                Err(e) => {
                    if i + 1 < self.stores.len() {
                        tracing::warn!(target: LOG, "cache store {} failed, trying the next one: {}", i + 1, e.message());
                    }
                    last = Some(e);
                }
            }
        }
        Err(last.unwrap_or_else(|| Error::internal("The failover cache has no stores to use")))
    }
}

#[async_trait::async_trait]
impl CacheDriver for FailoverDriver {
    async fn get(&self, key: &str) -> Result<Option<String>> {
        self.first_working(|s| s.get(key)).await
    }
    async fn put(&self, key: &str, value: String, ttl: Option<Duration>) -> Result<()> {
        self.first_working(|s| s.put(key, value.clone(), ttl)).await
    }
    async fn add(&self, key: &str, value: String, ttl: Option<Duration>) -> Result<bool> {
        self.first_working(|s| s.add(key, value.clone(), ttl)).await
    }
    async fn increment(&self, key: &str, by: i64) -> Result<Option<i64>> {
        self.first_working(|s| s.increment(key, by)).await
    }
    async fn touch(&self, key: &str, ttl: Duration) -> Result<bool> {
        self.first_working(|s| s.touch(key, ttl)).await
    }
    async fn forget(&self, key: &str) -> Result<bool> {
        self.first_working(|s| s.forget(key)).await
    }
    async fn flush(&self) -> Result<()> {
        self.first_working(|s| s.flush()).await
    }
    async fn compare_and_swap(&self, key: &str, expected: Option<&str>, value: String, ttl: Option<Duration>) -> Result<bool> {
        self.first_working(|s| s.compare_and_swap(key, expected, value.clone(), ttl)).await
    }
    async fn acquire_lock(&self, name: &str, owner: &str, ttl: Option<Duration>) -> Result<bool> {
        self.first()?.acquire_lock(name, owner, ttl).await
    }
    async fn release_lock(&self, name: &str, owner: &str) -> Result<bool> {
        self.first()?.release_lock(name, owner).await
    }
    async fn force_release_lock(&self, name: &str) -> Result<()> {
        self.first()?.force_release_lock(name).await
    }
    async fn refresh_lock(&self, name: &str, owner: &str, ttl: Duration) -> Result<bool> {
        self.first()?.refresh_lock(name, owner, ttl).await
    }
    async fn lock_owner(&self, name: &str) -> Result<Option<String>> {
        self.first()?.lock_owner(name).await
    }
    async fn prune(&self) -> Result<()> {
        let mut last = None;
        let mut pruned = false;
        for store in &self.stores {
            match store.prune().await {
                Ok(()) => pruned = true,
                Err(e) => last = Some(e),
            }
        }
        match last {
            Some(e) if !pruned => Err(e),
            _ => Ok(()),
        }
    }
}
