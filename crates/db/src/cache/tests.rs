use super::*;
use crate::{Db, Schema, Value};
use chyabrung_core::clock::travel;
use chyabrung_core::test_run;
use chyabrung_core::duration::DurationExt;

async fn wait(ms: u64) {
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

async fn cache_db() -> Db {
    let db = Db::memory().await.unwrap();
    let mut schema = Schema::new(db.dialect());
    schema.create("cache", |table| {
        table.string("cache_key").primary();
        table.text("value");
        table.big_integer("expires_at").index();
    });
    schema.create("cache_locks", |table| {
        table.string("lock_key").primary();
        table.string("owner");
        table.big_integer("expires_at").index();
    });
    for sql in schema.statements() {
        db.execute(sql, Vec::<Value>::new()).await.unwrap();
    }
    db
}

async fn conformance(store: CacheStore) {
    test_run::scope(values(store.clone())).await;
    test_run::scope(locks(store.clone())).await;
    test_run::scope(counters(store.clone())).await;
    test_run::scope(flexible(store)).await;
}

async fn values(store: CacheStore) {
    store.flush().await.unwrap();

    store.put("a", vec![1, 2], 60.seconds()).await.unwrap();
    assert_eq!(store.get::<Vec<i32>>("a").await.unwrap(), Some(vec![1, 2]));
    assert_eq!(store.get_or("nope", 7).await.unwrap(), 7);
    assert!(store.has("a").await.unwrap());
    assert!(store.missing("b").await.unwrap());
    assert!(store.get::<String>("a").await.is_err());

    assert!(!store.add("a", 1, 60.seconds()).await.unwrap());
    assert!(store.add("b", "x", 60.seconds()).await.unwrap());
    store.forever("f", true).await.unwrap();

    let mut calls = 0;
    let v: String = store.remember("r", 60.seconds(), || { calls += 1; async { Ok("x".to_string()) } }).await.unwrap();
    let v2: String = store.remember("r", 60.seconds(), || async { Ok("y".to_string()) }).await.unwrap();
    assert_eq!((v.as_str(), v2.as_str(), calls), ("x", "x", 1));
    let failed: Result<i32> = store.remember("rf", 60.seconds(), || async { Err(Error::bad_request("no")) }).await;
    assert!(failed.is_err());
    assert!(store.missing("rf").await.unwrap());
    assert_eq!(store.remember_forever("rr", || async { Ok(5) }).await.unwrap(), 5);

    store.put("t", 1, 30.seconds()).await.unwrap();
    travel(31.seconds());
    assert!(store.missing("t").await.unwrap());
    assert!(store.add("t", 2, 60.seconds()).await.unwrap());
    assert!(store.touch("t", 30.seconds()).await.unwrap());
    assert!(!store.touch("gone", 30.seconds()).await.unwrap());
    travel(31.seconds());
    assert!(store.missing("t").await.unwrap());
    assert!(store.has("f").await.unwrap());

    store.put("z", 1, Duration::ZERO).await.unwrap();
    assert!(store.missing("z").await.unwrap());
    store.put("b", "x", 60.seconds()).await.unwrap();
    assert_eq!(store.pull::<String>("b").await.unwrap(), Some("x".into()));
    assert!(store.missing("b").await.unwrap());
    store.put("once", 1, 60.seconds()).await.unwrap();
    let pull = || store.pull::<i32>("once");
    let (a, b, c) = tokio::join!(pull(), pull(), pull());
    assert_eq!([a, b, c].into_iter().filter(|v| v.as_ref().unwrap().is_some()).count(), 1);

    store.put_many([("m1", 1), ("m2", 2)], 60.seconds()).await.unwrap();
    assert_eq!(store.many::<i32, _>(["m1", "nope", "m2"]).await.unwrap(), vec![Some(1), None, Some(2)]);
    assert!(store.forget("m1").await.unwrap());
    assert!(!store.forget("m1").await.unwrap());

    assert!(store.compare_and_swap("cas", None::<i32>, 1, 60.seconds()).await.unwrap());
    assert!(!store.compare_and_swap("cas", None::<i32>, 2, 60.seconds()).await.unwrap());
    assert!(!store.compare_and_swap("cas", Some(5), 2, 60.seconds()).await.unwrap());
    assert!(store.compare_and_swap("cas", Some(1), 2, 60.seconds()).await.unwrap());
    assert_eq!(store.get::<i32>("cas").await.unwrap(), Some(2));

    store.put("old", 1, 10.seconds()).await.unwrap();
    travel(11.seconds());
    store.prune().await.unwrap();
    assert!(store.missing("old").await.unwrap());

    store.flush().await.unwrap();
    assert!(store.missing("f").await.unwrap());
    assert!(store.missing("a").await.unwrap());
}

async fn counters(store: CacheStore) {
    assert_eq!(store.increment("n", 5).await.unwrap(), None);
    store.forever("n", 5).await.unwrap();
    assert_eq!(store.increment("n", 5).await.unwrap(), Some(10));
    assert_eq!(store.decrement("n", 3).await.unwrap(), Some(7));
    assert_eq!(store.get::<i64>("n").await.unwrap(), Some(7));
    store.put("word", "x", 60.seconds()).await.unwrap();
    assert!(store.increment("word", 1).await.is_err());
    assert_eq!(store.get::<String>("word").await.unwrap(), Some("x".into()));

    assert_eq!(store.increment_or_add("hits", 1, 60.seconds()).await.unwrap(), 1);
    assert_eq!(store.increment_or_add("hits", 1, 60.seconds()).await.unwrap(), 2);
    travel(61.seconds());
    assert_eq!(store.increment_or_add("hits", 1, 60.seconds()).await.unwrap(), 1);

    store.put("short", 1, 10.seconds()).await.unwrap();
    store.increment("short", 1).await.unwrap();
    travel(11.seconds());
    assert!(store.missing("short").await.unwrap());

    use chyabrung_core::rate_limit::{attempt, Limit};
    let limit = Limit::per_minute(2);
    assert_eq!(
        attempt(&store, "rl", limit)
            .await
            .unwrap()
            .unwrap()
            .remaining(),
        1
    );
    assert_eq!(
        attempt(&store, "rl", limit)
            .await
            .unwrap()
            .unwrap()
            .remaining(),
        0
    );
    assert!(attempt(&store, "rl", limit).await.unwrap().is_err());
    travel(61.seconds());
    assert_eq!(
        attempt(&store, "rl", limit)
            .await
            .unwrap()
            .unwrap()
            .remaining(),
        1
    );
}

async fn locks(store: CacheStore) {
    let first = store.lock("job", 10.seconds());
    let second = store.lock("job", 10.seconds());
    assert!(first.acquire().await.unwrap());
    assert!(!second.acquire().await.unwrap());
    assert!(!second.release().await.unwrap());
    assert_eq!(second.get(|| async { Ok(1) }).await.unwrap(), None);

    let err = second.block(100.milliseconds(), || async { Ok(1) }).await.unwrap_err();
    assert_eq!(err.status().as_u16(), 423);
    assert!(err.is::<LockTimeout>());

    assert!(first.refresh().await.unwrap());
    assert!(!second.refresh_for(10.seconds()).await.unwrap());
    let restored = store.restore_lock("job", first.owner());
    assert!(restored.refresh().await.is_err());
    assert!(restored.refresh_for(10.seconds()).await.unwrap());
    assert!(restored.release().await.unwrap());

    assert_eq!(second.get(|| async { Ok(1) }).await.unwrap(), Some(1));
    let failed: Result<Option<i32>> = second.get(|| async { Err(Error::bad_request("no")) }).await;
    assert!(failed.is_err());
    assert!(first.acquire().await.unwrap());
    first.force_release().await.unwrap();
    assert_eq!(second.block(1.seconds(), || async { Ok(2) }).await.unwrap(), 2);

    assert!(first.acquire().await.unwrap());
    travel(11.seconds());
    assert!(second.acquire().await.unwrap());
    assert!(!first.release().await.unwrap());
    assert!(second.release().await.unwrap());

    let held = store.lock("cancelled", 60.seconds());
    let slow = held.get(|| async {
        wait(10_000).await;
        Ok(())
    });
    assert!(tokio::time::timeout(Duration::from_millis(50), slow).await.is_err());
    let mut freed = false;
    for _ in 0..50 {
        wait(10).await;
        if store.lock("cancelled", 60.seconds()).get(|| async { Ok(()) }).await.unwrap().is_some() {
            freed = true;
            break;
        }
    }
    assert!(freed, "a cancelled `get` releases its lock");
}

async fn flexible(store: CacheStore) {
    let v: i32 = store.flexible("flex", 60.seconds(), 120.seconds(), || async { Ok(1) }).await.unwrap();
    let v2: i32 = store.flexible("flex", 60.seconds(), 120.seconds(), || async { Ok(2) }).await.unwrap();
    assert_eq!((v, v2), (1, 1));
    travel(61.seconds());
    let served: i32 = store.flexible("flex", 60.seconds(), 120.seconds(), || async { Ok(3) }).await.unwrap();
    assert_eq!(served, 1);
    let mut refreshed = None;
    for _ in 0..50 {
        wait(20).await;
        refreshed = store.get::<i32>("flex").await.unwrap();
        if refreshed == Some(3) {
            break;
        }
    }
    assert_eq!(refreshed, Some(3));
    travel(200.seconds());
    let recomputed: i32 = store.flexible("flex", 60.seconds(), 120.seconds(), || async { Ok(4) }).await.unwrap();
    assert_eq!(recomputed, 4);
}

#[tokio::test]
async fn memory_store() {
    conformance(CacheStore::memory()).await;
}

#[tokio::test]
async fn file_store() {
    let dir = tempfile::tempdir().unwrap();
    conformance(CacheStore::file(dir.path())).await;
}

#[tokio::test]
async fn half_a_file_does_not_take_a_key_forever() {
    fn files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        let paths = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path());
        paths.flat_map(|p| if p.is_dir() { files(&p) } else { vec![p] }).collect()
    }
    let dir = tempfile::tempdir().unwrap();
    let store = CacheStore::file(dir.path());
    assert!(store.add("x", &1, 60.seconds()).await.unwrap());
    let path = files(dir.path()).pop().unwrap();
    std::fs::write(&path, "").unwrap();
    assert!(!store.add("x", &2, 60.seconds()).await.unwrap(), "another app may be writing it");
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(120);
    std::fs::File::options().write(true).open(&path).unwrap().set_modified(old).unwrap();
    assert!(store.add("x", &2, 60.seconds()).await.unwrap());
    assert_eq!(store.get::<i32>("x").await.unwrap(), Some(2));
}

#[tokio::test]
async fn database_store() {
    let db = cache_db().await;
    conformance(DatabaseStore::new().on(&db).into()).await;
}

#[tokio::test]
async fn database_locks_can_live_in_another_database() {
    let values = cache_db().await;
    let locks = cache_db().await;
    let store: CacheStore = DatabaseStore::new().on(&values).lock_on(&locks).into();
    assert!(store.lock("x", 10.seconds()).acquire().await.unwrap());
    let held: Vec<serde_json::Value> = locks.select("SELECT lock_key FROM cache_locks", Vec::<Value>::new()).await.unwrap();
    let elsewhere: Vec<serde_json::Value> = values.select("SELECT lock_key FROM cache_locks", Vec::<Value>::new()).await.unwrap();
    assert_eq!((held.len(), elsewhere.len()), (1, 0));
}

#[tokio::test]
async fn database_store_explains_a_missing_table() {
    let db = Db::memory().await.unwrap();
    let store: CacheStore = DatabaseStore::new().on(&db).into();
    let err = store.get::<i32>("x").await.unwrap_err();
    assert!(err.message().contains("chy make:migration create_cache_table"), "{}", err.message());
}

#[tokio::test]
async fn database_cache_writes_roll_back_with_a_transaction() {
    let db = cache_db().await;
    let store: CacheStore = DatabaseStore::new().into();
    let _ = db
        .transaction(|_| {
            let store = store.clone();
            async move {
                store.put("k", 1, 60.seconds()).await?;
                Err::<(), _>(Error::bad_request("roll back"))
            }
        })
        .await;
    db.scope(async { assert!(store.missing("k").await.unwrap()) }).await;
}

#[tokio::test]
async fn failover_store_skips_a_broken_one() {
    let broken: CacheStore = DatabaseStore::new().on(&Db::disconnected("down")).into();
    let store = CacheStore::failover([broken, CacheStore::memory()]);
    test_run::scope(values(store.clone())).await;
    test_run::scope(counters(store.clone())).await;
    assert!(store.lock("x", 10.seconds()).acquire().await.is_err(), "locks never fail over");
}

#[tokio::test]
async fn null_store_keeps_nothing() {
    let store = CacheStore::null();
    store.put("a", 1, 60.seconds()).await.unwrap();
    assert!(store.missing("a").await.unwrap());
    let v: i32 = store.remember("a", 60.seconds(), || async { Ok(3) }).await.unwrap();
    assert_eq!(v, 3);
    assert!(store.lock("x", 10.seconds()).acquire().await.unwrap());
    assert!(store.lock("x", 10.seconds()).acquire().await.unwrap());
}

#[tokio::test]
async fn memo_reads_the_store_once() {
    let store = CacheStore::memory();
    store.put("k", 1, 60.seconds()).await.unwrap();
    let memo = store.memo();
    assert_eq!(memo.get::<i32>("k").await.unwrap(), Some(1));
    store.put("k", 2, 60.seconds()).await.unwrap();
    assert_eq!(memo.get::<i32>("k").await.unwrap(), Some(1));
    memo.put("k", 3, 60.seconds()).await.unwrap();
    assert_eq!(memo.get::<i32>("k").await.unwrap(), Some(3));
    memo.forget("k").await.unwrap();
    assert_eq!(memo.get::<i32>("k").await.unwrap(), None);
}

#[tokio::test]
async fn config_finds_named_stores() {
    let reports = CacheStore::memory();
    let config = CacheConfig::from_env()
        .with_default("reports")
        .add_store("reports", reports.clone())
        .add_store("fast", StoreConfig::failover(["reports", "memory"]))
        .add_store("custom", StoreConfig::custom("mine"))
        .extend("mine", |_| Ok(CacheStore::null()));
    config.default_store().unwrap().put("x", 1, 60.seconds()).await.unwrap();
    assert_eq!(reports.get::<i32>("x").await.unwrap(), Some(1));
    assert_eq!(config.store("fast").unwrap().get::<i32>("x").await.unwrap(), Some(1));
    config.store("memory").unwrap().put("m", 1, 60.seconds()).await.unwrap();
    assert!(config.store("memory").unwrap().has("m").await.unwrap(), "each store is made once");
    config.store("custom").unwrap().put("c", 1, 60.seconds()).await.unwrap();
    assert!(config.store("custom").unwrap().missing("c").await.unwrap());

    let err = config.store("nope").unwrap_err();
    assert!(err.message().contains("memory, file, database"));
    let err = CacheConfig::from_env().add_store("x", StoreConfig::custom("absent")).store("x").unwrap_err();
    assert!(err.message().contains(".extend(\"absent\""));
    let err = CacheConfig::from_env().add_store("loop", StoreConfig::failover(["loop"])).store("loop").unwrap_err();
    assert!(err.message().contains("itself"));
}

#[tokio::test]
async fn scope_and_spawn_share_the_store() {
    let store = CacheStore::memory();
    store
        .scope(async {
            Cache::put("k", 1, 60.seconds()).await.unwrap();
            let seen = crate::task::spawn(async { Cache::get::<i32>("k").await.unwrap() }).await.unwrap();
            assert_eq!(seen, Some(1));
        })
        .await;
    assert_eq!(store.get::<i32>("k").await.unwrap(), Some(1));
}

#[tokio::test]
async fn memcached_keys_are_checked() {
    let store = CacheStore::memcached("127.0.0.1:1");
    let err = store.get::<i32>("has space").await.unwrap_err();
    assert!(err.message().contains("spaces"));
    let err = store.get::<i32>("fine").await.unwrap_err();
    assert_eq!(err.status().as_u16(), 503);
}
