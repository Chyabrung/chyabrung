# Cache

The cache keeps a value for a while so your app doesn't compute or fetch it
again. Use `Cache` from anywhere: a handler, a job or a test. There is nothing
to register.

```rust
use chyabrung::prelude::*;

Cache::put("user:42:name", "Ann", 10.minutes()).await?;

let name: Option<String> = Cache::get("user:42:name").await?;
```

Every value has a lifetime: `30.seconds()`, `10.minutes()`, `2.hours()`,
`7.days()`, `1.month()`, or the moment it ends: `now().end_of_day()?`. Values are stored as JSON, so
anything with `Serialize` and `Deserialize` can be cached: numbers, strings,
vectors, your own structs.

## Choosing a store

Set `CACHE_STORE` in `.env`.

| `CACHE_STORE` | Values live in |
|---|---|
| `memory` (default) | this process's memory, gone on restart |
| `file` | files on disk |
| `database` | the `cache` and `cache_locks` tables |
| `redis` | a Redis or Valkey server |
| `memcached` | a Memcached server |
| `failover` | the first store in a list that works |
| `null` | nowhere: every read misses |

```sh
CACHE_STORE=redis
REDIS_URL=redis://127.0.0.1:6379
```

Redis needs the `redis` feature: `chy add redis`. Every other store works out
of the box.

Redis and Memcached keys start with `CACHE_PREFIX` so several apps can share
one server. By default the prefix is made from `APP_NAME`, like
`my_app_cache:`.

### Memory

Fast, and nothing to set up. Each process has its own copy, and it's empty
after a restart.

### File

Values are files under `CACHE_PATH` (default `storage/cache`). They are kept
across restarts and shared by processes on the same machine.

### Database

Values go in a `cache` table and locks in a `cache_locks` table. Add
a migration for them:

```sh
chy make:migration create_cache_table   # a file holding chyabrung::db::cache::tables!();
chy db:migrate
```

| Setting | Default |
|---|---|
| `DB_CACHE_CONNECTION` | the app's database. Set a database URL to keep the cache elsewhere |
| `DB_CACHE_TABLE` | `cache` |
| `DB_CACHE_LOCK_CONNECTION` | the same database as the values |
| `DB_CACHE_LOCK_TABLE` | `cache_locks` |

Expired rows are removed about once an hour. `chy cache:prune` removes them
now.

By default, cache writes made inside `Db::transaction` are part of the
transaction: if it rolls back, they roll back too. To keep the cache outside
your transactions, give it its own `DB_CACHE_CONNECTION`.

`flush` empties the whole table, including rows written by other apps that
share it.

### Redis

| Setting | Default |
|---|---|
| `REDIS_URL` | `redis://127.0.0.1:6379`, or built from `REDIS_HOST`, `REDIS_PORT`, `REDIS_PASSWORD` |
| `REDIS_CACHE_CONNECTION` | `REDIS_URL`. A Redis URL for values, for example `redis://127.0.0.1:6379/1` for database 1 |
| `REDIS_CACHE_LOCK_CONNECTION` | the same as the values |

Keys expire on their own. `flush` removes only keys that start with this
app's prefix.

### Memcached

`MEMCACHED_HOST` (default `127.0.0.1`) and `MEMCACHED_PORT` (default
`11211`). Keys can't contain spaces, and with the prefix they can be at most
250 characters long. Lifetimes are rounded up to whole seconds. Counters
can't go below zero. `flush` empties the whole server.

### Failover

`CACHE_FAILOVER` lists stores to try in order (default `database,memory`).
When one fails (for example, its server is down), the next one answers.
Values are not copied between them. Locks always use the first store and
never fail over.

### Null

Keeps nothing: every read misses, and every lock is granted. Use it to turn
caching off.

## Reading

```rust
let name: Option<String> = Cache::get("user:42:name").await?;   // None if missing or expired
let theme: String = Cache::get_or("theme", "light".to_string()).await?;

if Cache::has("user:42:name").await? { /* ... */ }
if Cache::missing("report").await? { /* ... */ }

let token: Option<String> = Cache::pull("invite:42").await?;     // read, then remove

let names: Vec<Option<String>> = Cache::many(["user:1:name", "user:2:name"]).await?;
```

If a value doesn't fit the type you ask for, you get a clear error instead
of a wrong value.

## Remember: get it, or compute it once

`remember` is the one you'll use most. It returns the cached value. If the
value is missing, it runs your code, keeps the result and returns it:

```rust
let stats = Cache::remember("stats", 5.minutes(), || async {
    Ok(json!({ "users": User::query().count().await? }))
})
.await?;
```

If your code returns an error, the error is passed on and nothing is cached.

`remember_forever` keeps the result until you `forget` it.

`flexible` never makes a visitor wait for a refresh. The value is fresh for
the first lifetime. After that, until the second lifetime, visitors get the
old value at once while a new one is computed in the background. After the
second lifetime, it is computed while the visitor waits:

```rust
let count: i64 = Cache::flexible("posts:count", 5.minutes(), 10.minutes(), || async {
    Post::query().count().await
})
.await?;
```

## Writing

```rust
Cache::put("user:42:name", "Ann", 10.minutes()).await?;
Cache::forever("settings", &settings).await?;

if Cache::add("report:started", true, 10.minutes()).await? {
    // only one request gets here: `add` stores only when the key is missing
}

Cache::put_many([("user:1:name", "Ann"), ("user:2:name", "Ben")], 10.minutes()).await?;

Cache::touch("report", 30.minutes()).await?;   // new lifetime, same value

// store only if the value is still what you read
let swapped = Cache::compare_and_swap("plan", Some("free"), "pro", 1.days()).await?;
```

## Counters

```rust
let hits = Cache::increment_or_add(&format!("hits:{ip}"), 1, 1.minutes()).await?;
if hits > 60 {
    return Err(Error::too_many_requests("Slow down"));
}

let visits: Option<i64> = Cache::increment("visits", 1).await?;   // None if there is no counter yet
let stock: Option<i64> = Cache::decrement("stock:7", 1).await?;
```

`increment_or_add` starts the counter if it is missing. `increment` and
`decrement` only change a counter that already exists, and keep its
lifetime.

## Removing

```rust
Cache::forget("user:42:name").await?;
Cache::flush().await?;   // everything in the store
```

From the terminal, `chy cache:clear` empties the store set by `CACHE_STORE`,
and `chy cache:clear redis` empties a store by name. `chy cache:prune`
removes expired values now. A `memory` store lives inside the running app,
so restart the app to clear it.

## Remembering reads for one request

When one request reads the same key many times, `memo` asks the store once
and remembers the answer until the request ends:

```rust
let settings: Option<Settings> = Cache::memo()?.get("settings").await?;
```

Writes and forgets through it update what it remembers. Use
`Cache::store("redis")?.memo()` for another store.

## Locks

A lock lets only one request or job at a time do something, across every
server that shares the store:

```rust
let built = Cache::lock("reports:monthly", 10.minutes())?
    .get(|| async {
        build_monthly_report().await
    })
    .await?;
// Some(result) if this call got the lock, None if someone else holds it
```

`block` waits for the lock instead of giving up:

```rust
Cache::lock("invoice:7", 30.seconds())?
    .block(5.seconds(), || async { charge(7).await })
    .await?;
```

If the lock is still taken when the wait ends, `block` returns a
`423 Locked` error. To handle that case yourself:

```rust
use chyabrung::db::cache::LockTimeout;

match Cache::lock("invoice:7", 30.seconds())?.block(5.seconds(), || async { charge(7).await }).await {
    Err(error) if error.is::<LockTimeout>() => { /* busy: try again later */ }
    other => other?,
}
```

`get` and `block` release the lock for you, even when your code fails or
the request is cancelled. To manage a lock by hand:

```rust
let lock = Cache::lock("import", 2.minutes())?;
if lock.acquire().await? {
    // ...
    lock.refresh().await?;   // hold it for another 2 minutes from now
    // ...
    lock.release().await?;
}
```

The lifetime is a safety net. A lock that is never released frees itself
when its lifetime ends. Dropping a `Lock` does not release it.

To release a lock in another place, such as a background job, pass along its
owner token:

```rust
let owner = lock.owner().to_string();
// later, in the job:
let lock = Cache::restore_lock("import", &owner)?;
lock.refresh_for(1.minutes()).await?;
lock.release().await?;
```

`force_release()` frees a lock whoever holds it.

## Background tasks

A task started with `tokio::spawn` doesn't know which app started it, so
`Cache` and models inside it may use another store or database.
`chyabrung::task::spawn` carries them along:

```rust
chyabrung::task::spawn(async move {
    let _ = Cache::forget("stats").await;
});
```

## More stores

```rust
Cache::store("redis")?.put("visits", 1, 1.days()).await?;
Cache::store("file")?.get::<Vec<String>>("report").await?;
```

The names are the `CACHE_STORE` values above. To add your own, edit
`src/config/cache.rs`:

```rust
use chyabrung::db::cache::{CacheConfig, DatabaseStore, StoreConfig};

pub fn cache() -> CacheConfig {
    CacheConfig::from_env()
        .add_store("reports", DatabaseStore::new().connection("postgres://localhost/reports").table("report_cache"))
        .add_store("fast", StoreConfig::failover(["redis", "database"]))
}
```

Put this in `src/config/cache.rs`. Register it in `src/lib.rs` with
`.state(config::cache::cache())` and in `src/main.rs` with
`config::cache::cache().install()`, so background jobs use it too. Then
`Cache::store("reports")` finds the store. `.with_default("fast")` changes
the store `Cache` uses when none is named.

Stores you can add:

| Store | Made with |
|---|---|
| memory | `CacheStore::memory()` |
| file | `CacheStore::file("storage/reports")` |
| database | `DatabaseStore::new()` with `.connection(url)`, `.on(&db)`, `.table(..)`, `.lock_connection(url)`, `.lock_on(&db)`, `.lock_table(..)` |
| Redis | `RedisStore::new()` with `.connection(url)`, `.lock_connection(url)`, `.prefix(..)` |
| Memcached | `CacheStore::memcached("127.0.0.1:11211")` |
| failover | `StoreConfig::failover(["redis", "database"])` |
| null | `CacheStore::null()` |

You can also use a store directly, without naming it:

```rust
let reports = CacheStore::file("storage/reports");
reports.put("monthly", &report, 1.days()).await?;
```

## Your own kind of store

Implement `CacheDriver`. It needs `get`, `put`, `add`, `increment`, `touch`,
`forget` and `flush`, all working on JSON text. Add it to your config with
`extend`:

```rust
CacheConfig::from_env()
    .extend("dynamo", |_name| Ok(CacheStore::custom(DynamoDriver::new())))
    .add_store("sessions", StoreConfig::custom("dynamo"))
```

Setting `CACHE_STORE=dynamo` also works.

`add` must be atomic. The lock methods (`acquire_lock`, `release_lock`,
`force_release_lock`, `refresh_lock`, `lock_owner`) have default versions
built on the others. Override them if your storage can do each one in a
single atomic step. Shared rate limits use `add` and `increment`, so make
`increment` atomic too. `compare_and_swap` has no default.

## Shared rate limits

The rate limiter counts in memory by default. Give it a cache store so all
your servers count together:

```rust
.middleware(rate_limit(60, 1.minutes()).store(Cache::store("redis")?))
```

## Tests

`#[chyabrung::test]` gives every test its own empty memory cache, whatever
`CACHE_STORE` says. Lifetimes follow the app clock, so move the clock
instead of sleeping:

```rust
use chyabrung_testing::travel;

#[chyabrung::test]
async fn reports_expire() {
    Cache::put("report", 1, 10.minutes()).await.unwrap();
    travel(11.minutes());
    assert!(Cache::missing("report").await.unwrap());
}
```

## Logs

Hits, misses, writes, forgets and flushes are logged at debug level under
`chyabrung::cache`:

```sh
RUST_LOG=info,chyabrung::cache=debug
```
