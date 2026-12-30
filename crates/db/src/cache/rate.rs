use super::CacheStore;
use chyabrung_core::rate_limit::RateLimitStore;
use chyabrung_core::reexports::futures_util::future::BoxFuture;
use chyabrung_core::Result;
use std::time::Duration;

impl RateLimitStore for CacheStore {
    fn read<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<Option<String>>> {
        Box::pin(self.driver.get(key))
    }
    fn swap<'a>(&'a self, key: &'a str, expected: Option<&'a str>, value: String, ttl: Duration) -> BoxFuture<'a, Result<bool>> {
        Box::pin(self.driver.compare_and_swap(key, expected, value, Some(ttl)))
    }
    fn remove<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move { self.driver.forget(key).await.map(|_| ()) })
    }
}
