use super::{now_ms, CacheStore};
use chyabrung_core::middleware::RateLimitStore;
use chyabrung_core::reexports::futures_util::future::BoxFuture;
use chyabrung_core::Result;
use std::time::Duration;

impl RateLimitStore for CacheStore {
    fn hit(&self, key: String, window: Duration) -> BoxFuture<'static, Result<(u64, Duration)>> {
        let store = self.clone();
        Box::pin(async move {
            let window = window.max(Duration::from_millis(1));
            let end_key = format!("{key}:end");
            // The store adds in one step, so hits at the same moment all count.
            let hits = store.increment_or_add(&key, 1, window).await?;
            if hits == 1 {
                let end = now_ms().saturating_add(window.as_millis() as i64);
                store.driver.put(&end_key, end.to_string(), Some(window)).await?;
                return Ok((1, window));
            }
            // Missing for a moment, while the first hit still writes it.
            let end = store.driver.get(&end_key).await?.and_then(|e| e.parse::<i64>().ok());
            let left = end.map_or(window, |e| Duration::from_millis((e - now_ms()).max(1) as u64));
            Ok((hits.max(1) as u64, left))
        })
    }
}
