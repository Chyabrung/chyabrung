# Routing

## Where routes live

Every project made with `chy new` keeps its URLs in `src/routes/`:

| File | What goes there |
|---|---|
| `src/routes/web.rs` | pages people open in a browser (`/`, `/about`, form handlers) |
| `src/routes/api.rs` | the JSON API under `/api`, WebSockets and server-sent events |
| `src/routes/mod.rs` | adds both to the app: the API first, then the web pages |

```rust
// src/routes/api.rs
pub fn register(app: App) -> App {
    app.group("/api", |r| {
        r.mount(PostController)
            // chy:resources (`chy make:resource` mounts new controllers above this line)
    })
}
```

`chy make:resource Comment` mounts its controller in `src/routes/api.rs`.
`chy routes` lists every route of the app.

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
        .listen("0.0.0.0:2007")            // HTTP/1.1 + HTTP/2, graceful shutdown on Ctrl-C/SIGTERM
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

## Controllers

A controller groups the routes of one feature under one prefix. Each method
with a route attribute becomes a route:

```rust
pub struct PostController;

#[controller("/posts")]
impl PostController {
    /// List posts.
    #[get("/")]
    async fn index(State(db): State<Db>) -> Result<Json<Vec<Post>>> {
        Ok(Json(Post::query().latest().get().await?))
    }

    #[get("/:id", name = "posts.show")]
    async fn show(State(db): State<Db>, Path(id): Path<i64>) -> Result<Json<Post>> {
        Ok(Json(Post::find(id).await?))
    }

    #[post("/")]
    async fn store(Valid(Json(input)): Valid<Json<PostRequest>>) -> StatusCode {
        StatusCode::CREATED
    }

    // No route attribute: an ordinary helper.
    fn page_size() -> u64 { 20 }
}

App::new().mount(PostController);                      // /posts, /posts/:id
App::new().group("/api", |r| r.mount(PostController)); // /api/posts, /api/posts/:id
```

- Handlers are `async fn` without `self`; share data with `.state(...)` and `State<T>`.
- Controller middleware: `#[controller("/admin", middleware = require_role("admin"))]`
  (repeat `middleware = ...` for several). It runs only for that controller's routes.
- `tag = "Posts"` sets the section in the [API docs](openapi.md) (default: the name without `Controller`).
- `chy make:controller PostController` writes one; `chy make:resource Post` also
  writes the model, migration, request type and a test, and mounts it.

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
