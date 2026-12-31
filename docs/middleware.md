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
| `cors()` | lets other websites call your app from the browser ([CORS](#cors)) |
| `Throttle::per_minute(60)` | how often each client may call a route ([Rate limiting](rate-limiting.md)) |
| `idempotency()` | a request sent twice does its work once ([Idempotency](idempotency.md)) |
| `timeout(duration)` | aborts slow handlers with `503` |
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
    .middleware(Throttle::per_minute(300))
```

## CORS

Browsers stop a page on one website from reading answers from another, unless
the other one allows it. If your frontend runs at `https://app.example.com` and
your app at `https://api.example.com`, allow the frontend's address:

```rust
App::new().middleware(cors().allow_origin("https://app.example.com"))
```

You do not need `cors()` when your pages and your routes share one address, or
for mobile apps and other servers: only browsers check this.

> **`cors()` on its own allows every website.** That suits a public API. For
> anything else, name the addresses with `.allow_origin(..)`.

### Allow several addresses

Call `.allow_origin(..)` once for each:

```rust
cors()
    .allow_origin("https://app.example.com")
    .allow_origin("http://localhost:5173")
```

Write the address exactly as the browser sends it: with `http://` or `https://`,
with the port if there is one, and without a path or a `/` at the end. Wildcards
such as `https://*.example.com` do not work.

### Allow only some routes

Add `cors()` to a group, or to one route:

```rust
App::new().routes(|route| {
    route.get("/", home);

    route
        .prefix("/api")
        .middleware(cors().allow_origin("https://app.example.com"))
        .group(|route| {
            route.get("/posts", posts);
        });
})
```

### Cookies

To let the other website send cookies, such as a login session, allow
credentials and name its address:

```rust
cors()
    .allow_origin("https://app.example.com")
    .allow_credentials(true)
```

The frontend asks for it too: `fetch(url, { credentials: "include" })`.

That is enough when both addresses share a domain, such as `app.example.com` and
`api.example.com`. For two different domains, browsers send the session cookie
only if you also set `sessions(key).same_site(SameSite::None)`, and some block
such cookies anyway. [Logging in with a token](frontend.md) avoids this.

`.allow_credentials(true)` without `.allow_origin(..)` allows nobody, because
any website could then read your users' data. The log shows an error when this
happens.

### Options

| method | what it does | default |
|--------|--------------|---------|
| `.allow_origin("https://..")` | allows one address; call it again for more | every address |
| `.allow_any_origin()` | allows every address | on, until you call `.allow_origin(..)` |
| `.allow_methods(&[Method::GET, Method::POST])` | the methods a page may use | `GET`, `POST`, `PUT`, `PATCH`, `DELETE`, `OPTIONS` |
| `.allow_headers(&["authorization", "content-type"])` | the headers a page may send | whichever it asks for |
| `.expose_headers(&["x-request-id"])` | the extra answer headers its JavaScript may read | none |
| `.allow_credentials(true)` | allows cookies; needs `.allow_origin(..)` | off |
| `.max_age(Duration::from_secs(600))` | how long the browser remembers the answer to a preflight | 1 hour |

Before some requests, such as a `PUT` or one that sends JSON, the browser first
asks for permission with an `OPTIONS` request, called a **preflight**. `cors()`
answers it for you, so you do not add a route for it.

### When the browser still blocks a request

- **"No 'Access-Control-Allow-Origin' header is present"**: compare the address
  in the message with your `.allow_origin(..)`, letter by letter. `http` and
  `https`, or two ports, are different addresses.
- **It only fails when the answer is an error, such as `401`**: a middleware
  added before `cors()` answered first. Add `cors()` before `authenticate()`,
  `require_auth()`, `csrf()` and rate limits.
- **"must not be the wildcard '*'"**: the page sends cookies. Name its address
  and add `.allow_credentials(true)`.
- **A `POST` answers `419`**: that is the [CSRF check](auth.md#csrf), not CORS.

CORS does not protect your routes: `curl` and other programs ignore it. Use
[authentication](auth.md) to decide who may call them.
