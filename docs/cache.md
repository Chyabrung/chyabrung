# Cache

```rust
let cache = Cache::from_env().await?;       // Redis if REDIS_URL is set (feature `redis`), else memory
let cache = Cache::memory();
let cache = Cache::redis("redis://127.0.0.1:6379", "myapp:").await?;

App::new().state(cache)                     // State<Cache> in handlers
```

```rust
cache.set("greeting", &"hello", Some(Duration::from_secs(60))).await?;
let g: Option<String> = cache.get("greeting").await?;
let exists = cache.has("greeting").await?;
cache.forget("greeting").await?;
let n = cache.increment("visits", 1).await?;             // atomic
let once: Option<String> = cache.pull("flash").await?;   // get + forget

// The workhorse: compute once, then serve from cache.
let stats: Stats = cache
    .remember("stats", Some(Duration::from_secs(300)), || async {
        Ok(Stats { users: User::query(&db).count().await? })
    })
    .await?;
```

Values are stored as JSON, so anything `Serialize + Deserialize` works.
Implement `CacheStore` to add another backend.
