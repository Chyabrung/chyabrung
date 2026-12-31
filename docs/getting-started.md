# Getting started

This tutorial takes you from an empty folder to a deployed app with a
database, authentication and server-rendered pages.

## 1. Install

You need Rust (stable, 1.94+) and a running [PostgreSQL](https://www.postgresql.org/download/) server.

```sh
cargo install chyabrung-cli      # installs the `chy` command
```

To add Chyabrung to an existing project instead, add it to `Cargo.toml` and enable the
features you need:

```toml
[dependencies]
chyabrung = { version = "0.4", features = ["postgres", "auth"] }
tokio = { version = "1", features = ["full"] }
```

Optional tools, used automatically when present:

| tool | used for | install |
|------|----------|---------|
| Tailwind standalone CLI | `style/app.css` → `public/app.css` | download into `./bin/tailwindcss` |
| `wasm32-unknown-unknown` target | Rust scripts in views | `rustup target add wasm32-unknown-unknown` |
| [Node.js](https://nodejs.org) | [React components](react.md) | from its website |
| `oha` | load-testing benchmarks | `cargo install oha` |

## 2. Create an app

```sh
chy new hello-app
cd hello-app
# set DB_USERNAME and DB_PASSWORD in .env
chy db:migrate                         # creates the database, with tables for users and logins
chy dev                                # http://127.0.0.1:2007
```

New apps use PostgreSQL; [other databases](configuration.md#database-settings) work too.

Two migrations are there from the start: `create_users_table`, with the model
`src/models/user.rs`, and `create_sessions_table`, which keeps
[who is logged in](auth.md#sessions-in-the-database).

`chy dev` builds the app, runs it, watches `src/`, `views/` and
`migrations/`, rebuilds on save and updates the page in your browser, keeping
what you typed.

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
#[model]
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
chy db:migrate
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

```sh
chy make:auth                          # an API to register, log in and reset a password
```

Or write it yourself. A new app already has the sessions, the CSRF check and a `User` model:

```rust
App::new()
    .middleware(database_sessions(key))            // logins, in the table `sessions`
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

```sh
chy make:view about
```

This creates `views/about.chy.rs`:

```html
{% extends "layouts.app" %}

{% block content %}
    <h1>About {{ name }}</h1>
{% endblock %}
```

Show it from a handler:

```rust
async fn about() -> View {
    view("about", data! { name: "us" })
}

route.get("/about", about);
```

See [Views](views.md) for loops, layouts and forms.

For buttons that save and update the page without a reload, use a
[live page](live.md). For charts and other rich parts, use
[React components](react.md). [Choosing a frontend](frontend.md) helps you pick.

## 8. Test

```rust
#[chyabrung::test]
async fn health_works() {
    let c = TestClient::new(app(test_db().await, Key::generate()));
    c.get("/health").send().await.assert_ok().assert_json_path("ok", true);
}
```

```sh
chy test
```

See [Testing](testing.md).

## 9. Deploy

```sh
chy deploy --dry-run   # see what would happen
chy deploy
```

This builds the app for production and runs it in Docker on your machine, at
<http://localhost:8000>. To deploy to your own server, add it to
`chyabrung.toml`:

```toml
[deploy]
target = "vps"

[deploy.vps]
host = "203.0.113.10"
domain = "shop.example.com"
email = "you@example.com"
```

Now `chy deploy` builds the app there, sets up Nginx and HTTPS, runs your
migrations, and switches to the new version once it is healthy.
`chy deploy:rollback` goes back. AWS and Cloudflare work the same way: see
[Deployment](deployment.md).
