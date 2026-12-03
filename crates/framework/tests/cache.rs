//! The cache inside an app: per-request memo, configured stores, shared
//! rate limits, background tasks and the test clock.

use chyabrung::db::cache::{CacheConfig, StoreConfig};
use chyabrung::prelude::*;
use chyabrung_testing::{travel, TestClient};

async fn memo_twice() -> Result<String> {
    let store = Cache::store("shared")?;
    store.put("k", 1, 1.minutes()).await?;
    let first: Option<i32> = store.memo().get("k").await?;
    store.put("k", 2, 1.minutes()).await?;
    let second: Option<i32> = store.memo().get("k").await?;
    Ok(format!("{first:?} {second:?}"))
}

async fn spawned() -> Result<String> {
    Cache::put("from-request", "yes", 1.minutes()).await?;
    let seen = chyabrung::task::spawn(async { Cache::get::<String>("from-request").await })
        .await
        .map_err(|e| Error::internal(e.to_string()))??;
    Ok(seen.unwrap_or_default())
}

fn app(shared: CacheStore) -> App {
    let config = CacheConfig::from_env().with_default("shared").add_store("shared", shared.clone());
    App::bare()
        .state(config)
        .middleware(rate_limit(2, 1.minutes()).key_by(|_| "everyone".into()).store(shared))
        .routes(|route| {
            route.get("/memo", memo_twice);
            route.get("/spawned", spawned);
        })
}

#[chyabrung::test]
async fn memo_lasts_one_request() {
    let c = TestClient::new(app(CacheStore::memory()));
    c.get("/memo").send().await.assert_ok().assert_see("Some(1) Some(1)");
}

#[chyabrung::test]
async fn spawned_tasks_keep_the_request_context() {
    let c = TestClient::new(app(CacheStore::memory()));
    c.get("/spawned").send().await.assert_ok().assert_see("yes");
}

#[chyabrung::test]
async fn rate_limits_are_shared_through_the_store() {
    let shared = CacheStore::memory();
    let one = TestClient::new(app(shared.clone()));
    let two = TestClient::new(app(shared));
    one.get("/spawned").send().await.assert_ok();
    two.get("/spawned").send().await.assert_ok();
    one.get("/spawned").send().await.assert_status(429);
    travel(61.seconds());
    two.get("/spawned").send().await.assert_ok();
}

#[chyabrung::test]
async fn each_test_gets_an_empty_cache_and_a_clock() {
    assert!(Cache::missing("anything").await.unwrap());
    Cache::put("k", 1, 1.minutes()).await.unwrap();
    travel(2.minutes());
    assert!(Cache::missing("k").await.unwrap());
}

#[chyabrung::test]
async fn tests_can_return_results() -> Result<()> {
    Cache::forever("k", 1).await?;
    assert_eq!(Cache::increment("k", 1).await?, Some(2));
    let _ = StoreConfig::failover(["memory"]);
    Ok(())
}
