use super::CacheDriver;
use chyabrung_core::Result;
use std::time::Duration;

pub(super) struct NullDriver;

#[async_trait::async_trait]
impl CacheDriver for NullDriver {
    async fn get(&self, _key: &str) -> Result<Option<String>> {
        Ok(None)
    }
    async fn put(&self, _key: &str, _value: String, _ttl: Option<Duration>) -> Result<()> {
        Ok(())
    }
    async fn add(&self, _key: &str, _value: String, _ttl: Option<Duration>) -> Result<bool> {
        Ok(true)
    }
    async fn increment(&self, _key: &str, _by: i64) -> Result<Option<i64>> {
        Ok(None)
    }
    async fn touch(&self, _key: &str, _ttl: Duration) -> Result<bool> {
        Ok(false)
    }
    async fn forget(&self, _key: &str) -> Result<bool> {
        Ok(false)
    }
    async fn flush(&self) -> Result<()> {
        Ok(())
    }
    async fn compare_and_swap(&self, _key: &str, _expected: Option<&str>, _value: String, _ttl: Option<Duration>) -> Result<bool> {
        Ok(true)
    }
    async fn acquire_lock(&self, _name: &str, _owner: &str, _ttl: Option<Duration>) -> Result<bool> {
        Ok(true)
    }
    async fn release_lock(&self, _name: &str, _owner: &str) -> Result<bool> {
        Ok(true)
    }
    async fn refresh_lock(&self, _name: &str, _owner: &str, _ttl: Duration) -> Result<bool> {
        Ok(true)
    }
    async fn lock_owner(&self, _name: &str) -> Result<Option<String>> {
        Ok(None)
    }
}
