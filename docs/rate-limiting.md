# Rate limiting

Limit how often somebody may do something: sign in, send messages, call your API.

## Limit a route

```rust
route.post("/messages", store).middleware(Throttle::per_minute(60));
```

Each client may send 60 messages a minute. One too many gets a `429` answer with
`Retry-After`, and your handler is not called. A logged-in user is counted by their
account, everybody else by their address.

For all routes, add it to the app or to a [group](routing.md):

```rust
App::new().middleware(Throttle::per_minute(300))
```

| Method | Allows |
|---|---|
| `Throttle::per_second(10)`, `per_minute(60)`, `per_hour(1000)`, `per_day(5000)` | that many in the time |
| `Throttle::per(100, 5.minutes())` | that many in a time of your own |
| `.and(Limit::per_day(100))` | a second limit that must be kept too |
| `.bucket("login")` | counted apart from other routes |
| `.by("team:7")` | one count for this key, instead of one per client |
| `.global()` | one count for all clients together |

Routes with the same limit share their count. Give a route a `bucket` if it should
have its own:

```rust
route
    .post("/login", login)
    .middleware(Throttle::per_minute(5).and(Limit::per_hour(30)).bucket("login"));
```

A request that was refused does not count, and the allowance comes back little by
little: with 60 a minute, one more is free every second.

### A limit that depends on the user

Write a small [middleware](middleware.md) that chooses the `Throttle`. It goes after
`authenticate()`, which finds out who the user is:

```rust
async fn by_plan(req: Request, next: Next) -> Response {
    let paid = auth::has_role("paid")(&req);
    Throttle::per_minute(if paid { 600 } else { 60 }).bucket("api").handle(req, next).await
}
```

## Limit anything else

`rate_limit::attempt` counts in your own code. Give it a name for what is limited:

```rust
async fn invite(user: Auth<User>, input: NewInvitation) -> Result<Redirect> {
    rate_limit::attempt(&format!("invitations:{}", user.id), Limit::per_hour(20)).await??;
    // ... send the invitation
    Ok(Redirect::to("/team"))
}
```

The two question marks: the first is for the cache, the second for the limit. An
attempt too many becomes a `429` answer. To do something else, look at the result:

```rust
match rate_limit::attempt("newsletter", Limit::per_day(1)).await? {
    Ok(quota) => println!("{} left", quota.remaining()),
    Err(limited) => println!("again in {} seconds", limited.retry_after().as_secs()),
}
```

| Function | Does |
|---|---|
| `rate_limit::attempt(key, limit)` | counts, and says whether it is allowed |
| `rate_limit::check(key, limit)` | says whether it would be allowed, without counting |
| `rate_limit::hit(key, limit)` | counts, without asking |
| `rate_limit::clear(key)` | starts again from zero |

For passwords, count every try before you look, so that many at once count too, and start
again after the right one:

```rust
let key = format!("login:{}", input.email);
rate_limit::attempt(&key, Limit::per_hour(30)).await??;
if !password::verify(&input.password, &user.password) {
    return Err(Error::unauthorized("Wrong email or password"));
}
rate_limit::clear(&key).await?;
```

## In jobs

A [job](jobs.md) that calls `rate_limit::attempt(..).await??` and is over the limit
goes back to the queue and runs when it is allowed again. This does not count as a
failed attempt.

## What the client sees

Every answer of a limited route has `X-RateLimit-Limit` and `X-RateLimit-Remaining`.
A `429` also has `Retry-After`, in seconds, and in JSON `details.retry_after`. The view
`errors/429.chy.rs` changes the page people see.

## Where the counts are

In the [cache](cache.md), so in memory for one server. With several servers, set
`CACHE_STORE` to one they share: `redis` or `database`. One limit can also use another
store:

```rust
Throttle::per_minute(300).store(Cache::store("redis")?)
```

If the cache cannot be reached, a `Throttle` lets requests through and logs the error.
`rate_limit::attempt(..).await?` gives the error instead. The login of `chy make:auth` uses it, so
nobody can guess passwords in that time.

Behind a proxy, set `TRUST_PROXY` to the header it always writes, `x-real-ip` or
`x-forwarded-for`, so clients are counted by their own address and not the proxy's.
`chy deploy` does this for you ([Behind a proxy](configuration.md#behind-a-proxy)). `.trust_proxy(true)` and `.trust_proxy(false)` override
the setting for one limit.

## Testing

Each test starts from zero. Send requests from different addresses with `with_ip`, and
move the clock with `travel`:

```rust
#[chyabrung::test]
async fn search_is_limited() {
    let c = client().await;
    for _ in 0..30 {
        c.get("/search").with_ip([203, 0, 113, 7]).send().await.assert_ok();
    }
    c.get("/search").with_ip([203, 0, 113, 7]).send().await.assert_status(429);
    travel(1.minutes());
    c.get("/search").with_ip([203, 0, 113, 7]).send().await.assert_ok();
}
```
