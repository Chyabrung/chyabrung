# Middleware

A middleware is an `async fn(Request, Next) -> impl IntoResponse`. Call
`next(req).await` to run the rest of the chain:

```rust
async fn timing(req: Request, next: Next) -> Response {
    let start = std::time::Instant::now();
    let mut res = next(req).await;
    let ms = start.elapsed().as_millis().to_string();
    res.headers_mut().insert("server-timing", format!("app;dur={ms}").parse().unwrap_or(http::HeaderValue::from_static("")));
    res
}

App::new().middleware(timing);
```

Short-circuit by returning without calling `next`:

```rust
async fn maintenance(req: Request, next: Next) -> Response {
    if std::env::var("MAINTENANCE").is_ok() {
        return Error::unavailable("Back soon").into_response();
    }
    next(req).await
}
```

- `App::middleware` adds **global** middleware. It runs for every request,
  including 404s. The first one added is the outermost.
- `route.middleware(m).group(|route| ...)` runs only for that group's routes,
  and `route.get(...).middleware(m)` only for that route.
- Closures capturing state work too: `.middleware(move |req, next| { ... })`.
- Implement the `Middleware` trait for configurable structs.

## Built-in middleware

| middleware | what it does |
|------------|--------------|
| `logger()` | one structured log line per request (method, path, status, latency, request id) |
| `request_id()` | reads or creates `X-Request-Id`, echoes it, extractable as `RequestId` |
| `cors()` | CORS + preflight. `.allow_origin("https://app.example")`, `.allow_credentials(true)` (requires explicit origins), `.allow_methods(..)`, `.max_age(..)` |
| `rate_limit(max, window)` | fixed window per client IP (IPv6 per /64 network). `.trust_proxy(true)`, `.key_by(|req| ...)`, `.store(cache_store)` to share counts between servers. Sends `X-RateLimit-*` and `Retry-After` |
| `timeout(duration)` | aborts slow handlers with `408` |
| `secure_headers()` | `nosniff`, `X-Frame-Options`, referrer policy, COOP, permissions policy; `.hsts(secs)`, `.csp(policy)` |
| `sessions(key)` | cookie sessions (auth) |
| `csrf()` | CSRF protection (auth) |
| `authenticate()` | JWT bearer / session identity (auth) |
| `require_auth()`, `require_role(..)`, `require_permission(..)` | guards (auth) |
| `tenancy(domain, resolver)` | subdomain tenants (tenancy) |

Responses are [compressed](performance.md) without middleware.

A typical production stack:

```rust
App::new()
    .middleware(request_id())
    .middleware(logger())
    .middleware(secure_headers().hsts(31_536_000))
    .middleware(cors().allow_origin("https://app.example.com"))
    .middleware(timeout(Duration::from_secs(30)))
    .middleware(rate_limit(300, Duration::from_secs(60)))
```

Behind a proxy, set `TRUST_PROXY` to the header it always writes, `x-real-ip` or
`x-forwarded-for`, so visitors are counted by their own address and not the
proxy's. `chy deploy` does this for you. `.trust_proxy(true)` and
`.trust_proxy(false)` override the setting for one limit.

The rate limiter keeps its counters in memory. When several servers run the
app, keep them in a shared [cache store](cache.md) so the servers count
together:

```rust
.middleware(rate_limit(300, 1.minutes()).store(Cache::store("redis")?))
```

If the store fails, requests are let through and the error is logged.
