# Routing

## Where routes live

Every project made with `chy new` keeps its URLs in `src/routes/`, one line
per route:

| File | What goes there | URLs |
|---|---|---|
| `src/routes/web.rs` | pages people open in a browser, form handlers, the WebSocket | `/...` |
| `src/routes/api.rs` | the JSON API for apps and other services | `/api/...` |
| `src/routes/mod.rs` | puts `api.rs` under `/api`, then adds `web.rs` | |

```rust
// src/routes/api.rs: every URL here starts with /api
use crate::controllers::*;
use chyabrung::prelude::*;

pub fn routes(route: &mut Route) {
    route.post("/auth/login", AuthController::login);
    route.get("/me", AuthController::me);
    route.resource("/posts", PostController);
}
```

```rust
// src/routes/mod.rs
pub fn routes(route: &mut Route) {
    route.prefix("/api").group(api::routes);
    web::routes(route);
}

// src/lib.rs
App::new().routes(routes::routes)
```

`chy make:resource Comment` adds `route.resource("/comments", CommentController);`
to `src/routes/api.rs`. `chy routes` lists every route of the app.

## Adding routes

```rust
pub fn routes(route: &mut Route) {
    route.get("/", home);
    route.post("/posts", PostController::store);
    route.put("/posts/{id}", PostController::update);
    route.patch("/posts/{id}", PostController::update);
    route.delete("/posts/{id}", PostController::destroy);
    route.options("/posts", preflight);
    route.any("/webhook", webhook);            // every method
}
```

A handler is an `async fn` (or closure) whose arguments are
[extractors](extractors.md). Pass a controller method
(`PostController::store`), a plain function (`home`) or a closure
(`|| async { "pong" }`).

## The app

```rust
use chyabrung::prelude::*;

#[tokio::main]
async fn main() {
    App::new()                       // loads .env, installs the log subscriber
        .state(Db::connect_env().await)
        .middleware(logger())
        .routes(|route| {
            route.get("/", || async { "Hello" });
        })
        .listen("0.0.0.0:2007")      // HTTP/1.1 + HTTP/2, graceful shutdown on Ctrl-C/SIGTERM
        .await;
}
```

- `.routes(...)` takes a closure or a `routes(route: &mut Route)` function,
  and can be called more than once.
- `listen(addr)` logs and exits with status 1 if the port can't be bound;
  `try_listen(addr)` returns the error instead.
- `serve()` binds `APP_HOST`:`APP_PORT` (or `[app] host/port` in `chyabrung.toml`).
- `App::bare()` skips `.env` loading and logging setup (handy in tests).

## Path parameters

| pattern | matches | extract with |
|---------|---------|--------------|
| `/users/{id}` | `/users/42` | `Path<i64>` |
| `/teams/{team}/users/{user}` | `/teams/a/users/7` | `Path<(String, u32)>` or a struct |
| `/files/{*path}` | `/files/a/b/c.txt` | `Path<String>` → `"a/b/c.txt"` |

Values are percent-decoded. A value that doesn't parse (e.g. `abc` for
`i64`) returns `400`. To answer `404` instead, or to let another route have
the address, add a [rule](#rules-for-parameters). `{*path}` takes the rest of the URL, so it must be the
last segment. Writing `:id` instead of `{id}` stops the app at startup with
a message saying which route to fix.

### Optional parameters

Put a `?` after the name, and the address also works without it. The handler takes an
`Option`:

```rust
route.get("/posts/{page?}", index).name("posts.index");   // /posts and /posts/2

async fn index(Path(page): Path<Option<u64>>) -> Result<Vec<Post>> {
    Ok(Post::query().latest().paginate(page.unwrap_or(1), 20).await?.data)
}
```

With several parameters, use a tuple: `Path((year, month)): Path<(i32, Option<u32>)>` for
`/archive/{year}/{month?}`.

- Only optional parameters can come after an optional one.
- In links, leave the parameter out: `route("posts.index")` is `/posts`, and
  `route("posts.index", page=2)` is `/posts/2`.
- The [API docs](openapi.md) list both addresses.

### Rules for parameters

Say what a value has to look like. An address with another value does not match the route:

```rust
route.get("/users/{id}", UserController::show).where_number("id");
route.get("/users/{name}", UserController::by_name);
```

`/users/7` goes to `show`, and `/users/ann` to `by_name`. Routes with rules are asked first, so
the order of these lines does not matter. When no other route fits, the visitor gets a `404`.

| Rule | Allows |
|---|---|
| `.where_number("id")` | digits: `42` |
| `.where_alpha("name")` | the letters a to z and A to Z |
| `.where_alpha_numeric("code")` | those letters and digits |
| `.where_uuid("id")` | a UUID |
| `.where_ulid("id")` | a ULID |
| `.where_in("status", ["open", "closed"])` | one of these values |
| `.where_("slug", "[a-z0-9-]+")` | what the regular expression matches, from start to end |

Add one line for each parameter. A group or a resource takes rules for all its routes, and a
route's own rule goes before that of its group:

```rust
route.resource("/posts", PostController).where_number("id");

route.prefix("/teams/{team}").where_number("team").group(|route| {
    route.get("/", TeamController::show);
});
```

A rule only looks at the text. `.where_number("id")` does not check that the user exists; a
[model as an argument](#what-a-handler-can-ask-for) does. A rule for a parameter that is not in
the path stops the app at startup.

## Groups

Start a group with `prefix`, `middleware` or `name`, chain more of them,
then list its routes in `group`:

```rust
route.prefix("/admin").middleware(require_role("admin")).name("admin.").group(|route| {
    route.get("/", AdminController::dashboard).name("dashboard"); // GET /admin, named admin.dashboard
    route.get("/stats", StatsController::index);                // GET /admin/stats
});

route.middleware(require_auth()).group(|route| {
    route.get("/account", AccountController::show);
});
```

- `.prefix("/admin")` goes in front of every URL in the group.
- `.middleware(m)` runs for every route in the group, in the order added.
- `.name("admin.")` goes in front of every route name in the group.

Groups can be nested, and `group` also takes a function from another file:
`route.prefix("/api").group(api::routes)`.

## API versions

When apps depend on your API, put changes that would break them in a new version, and keep the
old one for a while:

```rust
// src/routes/api.rs
mod v1;
mod v2;

pub fn routes(route: &mut Route) {
    route.version("1").group(v1::routes);   // /api/v1/posts
    route.version("2").group(v2::routes);   // /api/v2/posts
}
```

Each version is a file with its own `pub fn routes`: `src/routes/api/v1.rs` and
`src/routes/api/v2.rs`. Names in the group begin with the version, such as `v1.posts.index`.

Versions can share a handler, which asks for the version:

```rust
async fn index(version: ApiVersion) -> Result<Json<Vec<Post>>> {
    let limit = if version == "1" { 100 } else { 20 };
    Ok(Json(Post::query().latest().limit(limit).get().await?))
}
```

### Retire an old version

```rust
route.version("1").deprecated("2027-01-01").sunset("2027-12-31").group(v1::routes);
```

- `.deprecated(day)`: since when nobody should start using it. Responses get the `Deprecation`
  header, and the [API docs](openapi.md) mark the routes.
- `.sunset(day)`: the day it stops working, in the `Sunset` header. The routes keep answering
  until you remove them.

Both also work on one route, and on any group.

### Choose the version with a header

The address can stay the same, and a header names the version:

```rust
route.version("1").by_header("X-Api-Version").default_version().group(v1::routes);
route.version("2").by_header("X-Api-Version").group(v2::routes);
```

```sh
curl -H "X-Api-Version: 2" https://example.com/api/posts
```

- Without the header, the client gets the version with `.default_version()`. If there is none,
  it gets a `400` that lists the versions. So does a version that does not exist.
- Responses say `Vary: X-Api-Version`, so caches keep the versions apart.
- The API docs can show one version for each address: the one you add last.

Versions in the address are easier to try in a browser and to see in logs. Start with those.

## Route options

Each route can have a name and its own middleware:

```rust
route.post("/login", AuthController::login)
    .name("login")
    .middleware(Throttle::per_minute(20));
```

With several, the first one runs first.

`.doc(|d| d.summary("Health check"))` changes how the route appears in the
[API docs](openapi.md).

## Named routes

```rust
route.get("/users/{id}", UserController::show).name("users.show");

async fn link(urls: UrlFor) -> Result<String> {
    urls.url("users.show", &[("id", "7")])     // "/users/7"
}
```

## Controllers

A controller groups the handlers of one feature. Every `async fn` in a
`#[controller]` block is a handler; plain `fn`s stay helpers:

```rust
pub struct PostController;

#[controller]
impl PostController {
    /// List posts.
    async fn index() -> Result<Vec<Post>> {
        Post::query().latest().get().await
    }

    /// One post (`404` if there is none).
    async fn show(post: Post) -> Post {
        post
    }

    /// Create a post.
    async fn store(input: PostRequest) -> Result<Created<Post>> {
        Ok(Created(Post::create(&input).await?))
    }

    /// Publish a post (logged in).
    async fn publish(user: Auth, mut post: Post) -> Result<Post> {
        post.edit(|post| {
            post.published = true;
            Ok(())
        })
        .await?;
        Ok(post)
    }

    fn page_size() -> u64 { 20 } // a helper, not a handler
}
```

Route its methods like any handler: `route.post("/posts/{id}/publish", PostController::publish)`.
The doc comment and the signature describe each method in the
[API docs](openapi.md).

- Handlers take no `self`. Each argument asks for something (see the table below), and the return value is the response.
- `#[controller(tag = "Blog")]` sets the API docs section (default: the name
  without `Controller`).
- `#[controller(resource = "/posts")]` gives it an address for
  [`controllers!()`](#add-controllers-automatically).
- `chy make:controller PostController` writes one; `chy make:resource Post`
  also writes the model, migration, request type and a test, and adds the route.

### What a handler can ask for

Write the arguments with a plain name and type. The framework fills them in:

| Argument | What you get | When it can't |
|---|---|---|
| `post: Post` (a model) | the row whose key is `{post}` or `{id}` in the URL | `404` |
| `input: PostRequest` (a `#[derive(Validate)]` type) | the request data, checked against its rules: the JSON or form body, or the query string for `GET` | `422` with a message per field |
| `user: Auth` | the logged-in user: `user.id`, `user.has_permission("posts.edit")` | `401` |
| `user: Auth<User>` | the logged-in user as your model, for [policies](authorization.md): `user.authorize(PostPolicy::update, &post).await?` | `401` |
| `db: Db`, `jwt: Jwt`, `mailer: Mailer`, `queue: Queue` | the service registered with `.state(...)` | `500` |
| `session: Session` | the visitor's session | `500` |
| `Path(slug): Path<String>` | a URL value that isn't a model | `400` |
| `Query(q): Query<T>`, `Json(v): Json<T>`, `Form(f): Form<T>` | the query, JSON or form, without rules | `400` |
| `State(x): State<MyThing>` | your own value registered with `.state(...)` | `500` |

The request type reads the body, so it must be the **last** argument.

### What a handler can return

| Return | Response |
|---|---|
| a model, `Vec<Model>`, `Page<Model>` | `200` with JSON |
| `Resource<PostResource>`, `ResourceCollection<PostResource>` | `200` with the JSON your [API resource](resources.md) describes |
| `Created(value)` | `201` with JSON |
| `NoContent` | `204` |
| `Json(value)`, `Html(text)`, a `String`, `Redirect::to("/")`, a `StatusCode` | as written |
| `Result<…>` of any of these | the value, or the error's status and JSON |

## Resources

`route.resource("/posts", PostController)` adds the standard routes for
the methods the controller has:

| Method | Route | Name |
|---|---|---|
| `index` | `GET /posts` | `posts.index` |
| `create` | `GET /posts/create` | `posts.create` |
| `store` | `POST /posts` | `posts.store` |
| `show` | `GET /posts/{id}` | `posts.show` |
| `edit` | `GET /posts/{id}/edit` | `posts.edit` |
| `update` | `PUT` and `PATCH /posts/{id}` | `posts.update` |
| `destroy` | `DELETE /posts/{id}` | `posts.destroy` |

A JSON API usually has `index`, `store`, `show`, `update` and `destroy`;
`create` and `edit` are for the HTML forms of a web app. Run middleware for
all of them with `route.resource("/posts", PostController).middleware(require_auth())`.

### Add controllers automatically

Instead of a line for each controller, let every controller name its own address:

```rust
// src/controllers/post_controller.rs
#[controller(resource = "/posts")]
impl PostController { /* index, store, show... */ }

// src/routes/api.rs
pub fn routes(route: &mut Route) {
    route.controllers(controllers!());
}
```

`controllers!()` looks through `src/controllers` and its subfolders while your app compiles, and
adds each controller that has `resource`, as `route.resource(...)` does. From then on,
`chy make:resource` and `chy make:controller` write the address into the new controller.

- **A new controller is open to everyone**, like any route. Put the ones that need a login in
  their own folder, and give that folder to a group:

  ```rust
  route.controllers(controllers!("src/controllers/public"));
  route.middleware(require_auth()).group(controllers!("src/controllers/members"));
  ```

  Don't use `controllers!()` without a folder next to this. It includes the subfolders, so the
  members' controllers would be there a second time, without the login.
- Only the methods in the table above are added. Other methods, such as `publish`, still need
  their line.
- A controller without `resource` is left out. Don't also add one that has it with
  `route.resource(...)`: the app stops at startup and names the route that is there twice.
- `chy routes` shows what was added.

## 404, 405, HEAD and OPTIONS

- Unknown paths → `404` JSON (`{"error":{"status":404,"code":"not_found",...}}`),
  or an HTML page for browsers. Set your own with `route.fallback(handler)`.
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
async fn d() -> NoContent { NoContent }                        // 204
async fn e() -> Redirect { Redirect::to("/login") }            // 303
async fn f() -> Created<User> { /* 201 + body */ }
async fn g() -> (StatusCode, [(&'static str, &'static str); 1], &'static str) {
    (StatusCode::OK, [("x-powered-by", "chyabrung")], "ok")
}
async fn h() -> (Cookie, Redirect) { (Cookie::new("theme", "dark"), Redirect::to("/")) }
async fn i() -> Result<Json<User>> { Err(Error::not_found("no such user")) }
```
