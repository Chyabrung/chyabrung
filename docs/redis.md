# Redis

Redis is a small, very fast database that keeps its data in memory. You don't need it to
start: the [cache](cache.md) works without it, and [jobs](jobs.md) can use your database.
Add it when your app runs on several servers, or when the cache gets a lot of use.

One Redis server can hold:

| | turn it on with |
|---|---|
| the [cache](cache.md), its locks and [rate limits](rate-limiting.md) | `CACHE_STORE=redis` |
| [background jobs](jobs.md) | `Queue::redis(...)` |
| [live updates](interactive.md#several-servers) between servers | `LIVE_CONNECTION=redis` |

## Setting up

Add the feature to your app:

```sh
chy add redis
```

Start a server on your computer, for example with Docker:

```sh
docker run -d -p 6379:6379 redis:7-alpine
```

Then set the address in `.env`:

```dotenv
REDIS_URL=redis://127.0.0.1:6379
```

With a password, write `redis://:password@host:6379`. A number at the end picks one of the
databases on the server: `redis://127.0.0.1:6379/1`. Valkey, a free copy of Redis, works the
same.

## Cache

```dotenv
CACHE_STORE=redis
```

That is all. Your code stays the same:

```rust
async fn count() -> Result<Json<i64>> {
    let count: i64 = Cache::remember("posts:count", 10.minutes(), || async {
        Post::query().count().await
    }).await?;
    Ok(Json(count))
}
```

Locks, rate limits and scheduled tasks that run on one server only use the cache too, so now
they count across all your servers.

Every key starts with a prefix made from `APP_NAME`, so several apps can share one server.
Set `CACHE_PREFIX` to choose it yourself. `chy cache:clear redis` removes only the keys with
that prefix.

To use Redis for some values and another store for the rest, name it:

```rust
async fn visit() -> Result<()> {
    Cache::store("redis")?.put("last_visit", now(), 1.days()).await?;
    Ok(())
}
```

More settings, such as another server for locks, are in [Cache](cache.md#redis).

## Jobs

```rust
async fn queue() -> Result<Queue> {
    let url = std::env::var("REDIS_URL").unwrap_or("redis://127.0.0.1:6379".into());
    Queue::redis(&url).await
}
```

Give the queue to your app with `.state(queue)` and start a worker, as in
[Jobs](jobs.md#running-workers). `chy queue:failed --redis` lists the jobs that failed.

If two apps share a server, give each a database of its own (`/1`, `/2`) or a name of its
own. Otherwise they take each other's jobs:

```rust
use chyabrung::jobs::RedisBackend;

async fn queue(url: &str) -> Result<Queue> {
    Ok(Queue::new(RedisBackend::connect(url, "shop").await?))
}
```

The `chy queue:` commands look for queues with the default name, so with a name of your
own they find nothing. A separate database keeps them working.

## Live updates

With several servers, a live update must reach the visitors of every one of them:

```dotenv
LIVE_CONNECTION=redis
```

See [Live updates](interactive.md#several-servers).

## Your own commands

For anything else Redis can do, use the `redis` crate itself:

```sh
cargo add redis@0.27 --features tokio-comp,connection-manager
```

```rust
use redis::{aio::ConnectionManager, AsyncCommands};

async fn connect(url: &str) -> Result<ConnectionManager> {
    Ok(ConnectionManager::new(redis::Client::open(url)?).await?)
}

async fn score(State(mut redis): State<ConnectionManager>, Path(player): Path<String>) -> Result<String> {
    let score: i64 = redis.zincr("scores", &player, 10).await?;
    Ok(format!("{player} has {score} points"))
}
```

Register the connection once with `App::new().state(connect(&url).await?)`. It is cheap to
copy, and connects again by itself when the connection breaks. Choose keys that can't
clash with those of the cache and the queue: these start with your cache prefix and with
`chy:`.

## When Redis is down

- The app starts without the cache server, but not without the server of a Redis queue.
- Reading or writing the cache gives an error, which is a `503` if you pass it on with `?`.
- Rate limits let everybody through and write to the log.
- Live updates connect again, and pages then fetch what they missed.

To go on with another cache store, list several:

```dotenv
CACHE_STORE=failover
CACHE_FAILOVER=redis,memory
```

See [Failover](cache.md#failover).

## In production

- Redis keeps data in memory, and may lose the last changes when it restarts. That is fine for
  a cache. For jobs, turn on its append-only file: `redis-server --appendonly yes`.
- Set a password, and don't open port 6379 to the internet.
- `rediss://` (with two s) is an encrypted connection.
- With the `redis` feature on, `chy` adds a Redis server to the Docker setup it makes for you.
  See [Deployment](deployment.md).

## Testing

You don't need a Redis server for tests: `#[chyabrung::test]` gives every test an empty cache
in memory, and `Queue::memory()` is a queue in memory.
