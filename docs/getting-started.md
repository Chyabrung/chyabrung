# Getting started

This tutorial takes you from an empty folder to a deployed app with a
database, authentication and server-rendered pages.

## 1. Install

You need Rust (stable, 1.80+).

```sh
cargo install chyabrung-cli      # installs the `chy` command
```

To add Chyabrung to an existing project instead, add it to `Cargo.toml` and enable the
features you need:

```toml
[dependencies]
chyabrung = { version = "0.2", features = ["sqlite", "auth"] }
tokio = { version = "1", features = ["full"] }
```

Optional tools, used automatically when present:

| tool | used for | install |
|------|----------|---------|
| Tailwind standalone CLI | `style/app.css` → `public/app.css` | download into `./bin/tailwindcss` |
| `wasm-bindgen` + `wasm32-unknown-unknown` | hydrating interactive islands | `cargo install wasm-bindgen-cli` and `rustup target add wasm32-unknown-unknown` |
| `oha` | load-testing benchmarks | `cargo install oha` |

## 2. Create an app

```sh
chy new hello-blog --template blog     # or: api, saas
cd hello-blog
chy migrate                            # applies migrations/*.sql
chy db:seed                            # runs database/seeds/*.sql
chy dev                                # http://127.0.0.1:2007
```

`chy dev` builds the app, runs it, watches `src/`, `app/` and
`migrations/`, rebuilds on save and reloads your browser.

## 3. Your first route

`src/lib.rs` builds the [`App`](routing.md). Add a JSON endpoint:

```rust
use chyabrung::prelude::*;

#[derive(Serialize)]
struct Health { ok: bool, version: &'static str }

async fn health() -> Json<Health> {
    Json(Health { ok: true, version: env!("CARGO_PKG_VERSION") })
}

// in src/routes/web.rs:
route.get("/health", health);
```

Handlers are plain `async fn`s. Arguments are [extractors](extractors.md)
(`Path`, `Query`, `Json`, `State`, `Session`, ...) and the return type is
anything that implements `IntoResponse`.

## 4. Talk to the database

```rust
#[derive(Debug, Serialize, Deserialize, Model)]
pub struct Post { pub id: i64, pub slug: String, pub title: String, pub body: String }

// GET /posts/{id}: the post is loaded from the URL, or the client gets a 404.
async fn show(post: Post) -> Post {
    post
}

// GET /posts/by-slug/{slug}
async fn by_slug(Path(slug): Path<String>) -> Result<Post> {
    Post::query().where_("slug", slug).first_or_fail().await   // 404 if missing
}
```

Create a migration and run it:

```sh
chy make:migration create_comments_table
chy migrate
```

See [Database](database.md) and [Migrations](migrations.md).

## 5. Validate input

```rust
#[derive(Deserialize, Validate)]
struct NewComment {
    #[validate(required, max = 2000)]
    body: String,
    #[validate(required, email)]
    email: String,
}

// Invalid input never reaches this function: the client already got a 422
// with a message for every field.
async fn create(input: NewComment) -> Result<Created<Comment>> {
    Ok(Created(Comment::create(&input).await?))
}
```

## 6. Add authentication

```rust
App::new()
    .middleware(sessions(Key::from_env()?))        // cookie sessions (APP_KEY)
    .middleware(csrf())                            // CSRF for forms
    .routes(|route| {
        route.post("/login", login);
        route.get("/admin", dashboard).middleware(require_role("admin"));
    })
```

Hash passwords with `password::hash`, verify with `password::verify`, log in
with `session.login(&Identity::new(user.id.to_string()).with_role("admin"))`.
See [Authentication](auth.md).

## 7. Pages

Create `app/about/page.rs`:

```rust
use chyabrung::ui::prelude::*;

pub fn page(cx: PageContext) -> impl IntoView {
    cx.title("About");
    view! { <h1 class="text-3xl font-bold">"About us"</h1> }
}
```

It is served at `/about`, wrapped in `app/layout.rs`. See [Frontend](frontend.md).

## 8. Test

```rust
#[tokio::test]
async fn health_works() {
    let c = TestClient::new(app(test_db().await, Key::generate()));
    c.get("/health").send().await.assert_ok().assert_json_path("ok", true);
}
```

```sh
cargo test
```

See [Testing](testing.md).

## 9. Deploy

Fill in `[deploy]` in `chyabrung.toml` and run:

```sh
chy deploy --dry-run   # review the systemd unit, Nginx site and script
chy deploy
```

This builds the app, uploads it, installs a systemd service, configures Nginx
as a reverse proxy and obtains a Let's Encrypt certificate. See [Deployment](deployment.md).
