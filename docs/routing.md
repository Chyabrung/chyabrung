# Routing

## The app

```rust
use chyabrung::prelude::*;

#[tokio::main]
async fn main() {
    App::new()                       // loads .env, installs the log subscriber
        .state(Db::connect_env().await)
        .middleware(logger())
        .get("/", home)
        .post("/posts", create_post)
        .put("/posts/:id", update_post)
        .patch("/posts/:id", patch_post)
        .delete("/posts/:id", delete_post)
        .any("/webhook", webhook)          // every method
        .listen("0.0.0.0:3000")            // HTTP/1.1 + HTTP/2, graceful shutdown on Ctrl-C/SIGTERM
        .await;
}
```

- `listen(addr)` logs and exits with status 1 if the port can't be bound;
  `try_listen(addr)` returns the error instead.
- `serve()` binds `APP_HOST`:`APP_PORT` (or `[app] host/port` in `chyabrung.toml`).
- `App::bare()` skips `.env` loading and logging setup (handy in tests).

## Path parameters

| pattern | matches | extract with |
|---------|---------|--------------|
| `/users/:id` | `/users/42` | `Path<i64>` |
| `/teams/:team/users/:user` | `/teams/a/users/7` | `Path<(String, u32)>` or a struct |
| `/files/*path` | `/files/a/b/c.txt` | `Path<String>` → `"a/b/c.txt"` |

`{id}` and `{*rest}` syntax is accepted too. Values are percent-decoded;
a value that doesn't parse (e.g. `abc` for `i64`) returns `400`.

## Groups and prefixes

```rust
App::new().group("/api/v1", |r| {
    r.middleware(authenticate().jwt(jwt))       // applies to this group only
        .get("/users", list_users)
        .group("/admin", |r| r.middleware(require_role("admin")).get("/stats", stats))
})
```

Build routers separately and mount them:

```rust
fn posts() -> Router {
    Router::new().get("/", index).get("/:id", show)
}
App::new().nest("/posts", posts())
```

## Named routes

```rust
App::new().get("/users/:id", show).name("users.show");

async fn link(urls: UrlFor) -> Result<String> {
    urls.url("users.show", &[("id", "7")])     // "/users/7"
}
```

## Route attributes

```rust
#[get("/hello/:name", name = "hello")]
async fn hello(Path(name): Path<String>) -> String {
    format!("Hello, {name}!")
}

App::new().mount(hello);
```

Available: `#[get]`, `#[post]`, `#[put]`, `#[patch]`, `#[delete]`, `#[head]`,
`#[options]` and `#[route("METHOD", "/path")]`.

## 404, 405, HEAD and OPTIONS

- Unknown paths → `404` JSON (`{"error":{"status":404,"code":"not_found",...}}`),
  or an HTML page for browsers. Override with `.fallback(handler)`.
- Known path, wrong method → `405` with an `Allow` header.
- `HEAD` is served by the `GET` handler without a body.
- `OPTIONS` returns `204` with `Allow` (CORS preflight is handled by `cors()`).
- `/users/1/` redirects (308) to `/users/1`.

Conflicting or duplicate routes are reported when the app starts.

## Responses

Handlers return anything that implements `IntoResponse`:

```rust
async fn a() -> &'static str { "text" }
async fn b() -> Html<String> { Html("<h1>hi</h1>".into()) }
async fn c() -> Json<User> { /* ... */ }
async fn d() -> StatusCode { StatusCode::NO_CONTENT }
async fn e() -> Redirect { Redirect::to("/login") }            // 303
async fn f() -> (StatusCode, Json<User>) { /* 201 + body */ }
async fn g() -> (StatusCode, [(&'static str, &'static str); 1], &'static str) {
    (StatusCode::OK, [("x-powered-by", "chyabrung")], "ok")
}
async fn h() -> (Cookie, Redirect) { (Cookie::new("theme", "dark"), Redirect::to("/")) }
async fn i() -> Result<Json<User>> { Err(Error::not_found("no such user")) }
```
