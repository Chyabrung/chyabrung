use super::CacheDriver;
use chyabrung_core::Result;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub(super) struct MemoDriver {
    inner: Arc<dyn CacheDriver>,
    seen: Mutex<HashMap<String, Option<String>>>,
}

impl MemoDriver {
    pub(super) fn new(inner: Arc<dyn CacheDriver>) -> Self {
        Self { inner, seen: Mutex::default() }
    }

    fn forget_seen(&self, key: &str) {
        self.seen.lock().unwrap_or_else(|e| e.into_inner()).remove(key);
    }
}

#[async_trait::async_trait]
impl CacheDriver for MemoDriver {
    async fn get(&self, key: &str) -> Result<Option<String>> {
        if let Some(v) = self.seen.lock().unwrap_or_else(|e| e.into_inner()).get(key) {
            return Ok(v.clone());
        }
        let value = self.inner.get(key).await?;
        self.seen.lock().unwrap_or_else(|e| e.into_inner()).insert(key.to_string(), value.clone());
        Ok(value)
    }
    async fn put(&self, key: &str, value: String, ttl: Option<Duration>) -> Result<()> {
        self.forget_seen(key);
        self.inner.put(key, value, ttl).await
    }
    async fn add(&self, key: &str, value: String, ttl: Option<Duration>) -> Result<bool> {
        self.forget_seen(key);
        self.inner.add(key, value, ttl).await
    }
    async fn increment(&self, key: &str, by: i64) -> Result<Option<i64>> {
        self.forget_seen(key);
        self.inner.increment(key, by).await
    }
    async fn touch(&self, key: &str, ttl: Duration) -> Result<bool> {
        self.forget_seen(key);
        self.inner.touch(key, ttl).await
    }
    async fn forget(&self, key: &str) -> Result<bool> {
        self.forget_seen(key);
        self.inner.forget(key).await
    }
    async fn flush(&self) -> Result<()> {
        self.seen.lock().unwrap_or_else(|e| e.into_inner()).clear();
        self.inner.flush().await
    }
    async fn compare_and_swap(&self, key: &str, expected: Option<&str>, value: String, ttl: Option<Duration>) -> Result<bool> {
        self.forget_seen(key);
        self.inner.compare_and_swap(key, expected, value, ttl).await
    }
    async fn acquire_lock(&self, name: &str, owner: &str, ttl: Option<Duration>) -> Result<bool> {
        self.inner.acquire_lock(name, owner, ttl).await
    }
    async fn release_lock(&self, name: &str, owner: &str) -> Result<bool> {
        self.inner.release_lock(name, owner).await
    }
    async fn force_release_lock(&self, name: &str) -> Result<()> {
        self.inner.force_release_lock(name).await
    }
    async fn refresh_lock(&self, name: &str, owner: &str, ttl: Duration) -> Result<bool> {
        self.inner.refresh_lock(name, owner, ttl).await
    }
    async fn lock_owner(&self, name: &str) -> Result<Option<String>> {
        self.inner.lock_owner(name).await
    }
    async fn prune(&self) -> Result<()> {
        self.inner.prune().await
    }
}
