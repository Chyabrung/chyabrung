<div align="center">

# Chyabrung 🥁

### Build with rhythm. The fullstack web framework for Rust.

Backend, database, auth, frontend, jobs, mail, storage and deployment —<br>
one framework, one language, one `cargo` command.

[![Crates.io](https://img.shields.io/crates/v/chyabrung.svg)](https://crates.io/crates/chyabrung)
[![Docs.rs](https://img.shields.io/docsrs/chyabrung)](https://docs.rs/chyabrung)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![MSRV](https://img.shields.io/badge/rust-1.80%2B-orange.svg)](https://www.rust-lang.org)
[![unsafe forbidden](https://img.shields.io/badge/unsafe-forbidden-success.svg)](https://github.com/rust-secure-code/safety-dance/)

[**Getting started**](docs/getting-started.md) ·
[**Documentation**](docs/README.md) ·
[**Examples**](examples/) ·
[**API reference**](https://docs.rs/chyabrung) ·
[**Benchmarks**](docs/benchmarks.md)

</div>

---

## Why Chyabrung?

Rust has excellent building blocks for the web — but shipping a real product
still means hand-wiring a router, an ORM, sessions, a frontend toolchain, a
job queue and a deploy script. **Chyabrung gives you all of it, designed to
work together**, in the spirit of Laravel and Next.js, with Rust's speed and
type safety.

- ⚡ **Fast** — a lean Tokio + Hyper core with HTTP/1.1 and HTTP/2, up to **1.9× lower dispatch overhead than Axum** in our benchmarks.
- 🧩 **Fullstack** — server-rendered Leptos pages, interactive islands and type-safe server functions, all in Rust.
- 🗄️ **Batteries included** — ORM with migrations, auth, validation, background jobs, mail, file storage and multi-tenancy.
- 🛠️ **Productive** — the `chy` CLI scaffolds projects, hot-reloads in development and deploys to a server in one command.
- 🪶 **Pay for what you use** — every heavy subsystem sits behind a Cargo feature, so the core stays small.
- 🔒 **Safe by default** — `#![forbid(unsafe_code)]`, Argon2id passwords, CSRF protection and secure headers out of the box.

> **Chyabrung** (च्याब्रुङ) is the traditional drum of the Limbu people of Nepal —
> a framework that keeps your whole stack in rhythm.

## At a glance

**A JSON API in a few lines**

```rust
use chyabrung::prelude::*;

#[derive(Serialize, Deserialize)]
struct User { id: i64, name: String }

async fn show_user(Path(id): Path<i64>, State(db): State<Db>) -> Result<Json<User>> {
    let user = db.table("users").find(id).await?;   // missing row → structured 404 JSON
    Ok(Json(user))
}

#[tokio::main]
async fn main() {
    App::new()
        .state(Db::connect_env().await)
        .middleware(logger())
        .get("/", || async { "Hello from Chyabrung 🥁" })
        .group("/api/v1", |r| r.get("/users/:id", show_user))
        .listen("0.0.0.0:3000")
        .await;
}
```

**Fullstack pages with file-based routing**

```rust
// app/blog/[slug]/page.rs  →  GET /blog/:slug   (server-rendered)
use chyabrung::prelude::*;
use chyabrung::ui::prelude::*;

pub async fn page(cx: PageContext) -> Result<impl IntoView> {
    let slug = cx.param("slug").unwrap_or_default().to_string();
    let db: Db = cx.state()?;
    let post: Post = Post::query(&db).where_("slug", slug).first_or_fail().await?;
    cx.title(post.title.clone());
    Ok(view! {
        <article>
            <h1>{post.title}</h1>
            <LikeButton initial=post.likes />   // an island: the only part hydrated in the browser
        </article>
    })
}
```

```rust
// src/api.rs  →  one function, callable from the browser, executed on the server
#[server]
pub async fn add_todo(title: String) -> Result<Todo, ServerFnError> {
    let db: chyabrung::db::Db = chyabrung::ui::server_fn::state()?;
    let id = db.table("todos").insert_get_id(&json!({ "title": title })).await?;
    Ok(db.table("todos").find(id).await?)
}
```

## Quick start

Install the CLI and create a project from a template:

```sh
cargo install chyabrung-cli              # installs the `chy` command

chy new my-blog --template blog          # templates: api · blog · saas
cd my-blog
chy migrate && chy db:seed
chy dev                                  # http://127.0.0.1:3000 with hot reload
```

Or add Chyabrung to an existing project:

```toml
[dependencies]
chyabrung = { version = "0.1", features = ["sqlite", "auth"] }
tokio = { version = "1", features = ["full"] }
```

New to Chyabrung? The [Getting started guide](docs/getting-started.md) walks you
from `chy new` to a production deploy.

## Features

<table>
<tr><th>Area</th><th>What you get</th></tr>
<tr><td><b>HTTP core</b></td><td>App builder · HTTP/1.1 + HTTP/2 (h2c) · graceful shutdown · <code>IntoResponse</code> for strings, <code>Json</code>, <code>Html</code>, status codes, tuples, <code>Redirect</code> and cookies · structured JSON errors · developer error pages</td></tr>
<tr><td><b>Routing</b></td><td>All HTTP methods · <code>:params</code> and <code>*wildcards</code> · groups and prefixes · named routes with <code>UrlFor</code> · <code>#[get("/path")]</code> attributes · automatic 404 / 405 / HEAD / OPTIONS</td></tr>
<tr><td><b>Extractors</b></td><td><code>Path</code> · <code>Query</code> · <code>Json</code> · <code>Form</code> · <code>State</code> · <code>Headers</code> · <code>Cookies</code> · <code>Multipart</code> uploads · <code>Extension</code> · <code>Valid&lt;T&gt;</code></td></tr>
<tr><td><b>Middleware</b></td><td>Plain <code>next(req)</code> functions · logger · CORS · gzip/deflate · rate limiting · request IDs · timeouts · secure headers</td></tr>
<tr><td><b>Database</b></td><td>Fluent query builder (joins, aggregates, pagination) · <code>#[derive(Model)]</code> with relationships, eager loading, timestamps and soft deletes · transactions · migrations · seeders · factories · PostgreSQL, MySQL and SQLite</td></tr>
<tr><td><b>Cache</b></td><td>In-memory or Redis · <code>get</code> / <code>set</code> / <code>remember</code> / <code>increment</code></td></tr>
<tr><td><b>Auth & security</b></td><td>Argon2id hashing · cookie sessions with flash data · JWT · <code>Auth</code> extractor · guards · roles and wildcard permissions · CSRF · Google and GitHub OAuth (PKCE)</td></tr>
<tr><td><b>Validation</b></td><td><code>#[derive(Validate)]</code> with <code>required</code>, <code>email</code>, <code>url</code>, <code>min</code>, <code>max</code>, <code>length</code>, <code>regex</code>, <code>custom</code>, <code>nested</code> → 422 with per-field messages</td></tr>
<tr><td><b>Frontend</b></td><td>Built on Leptos · file-based routing · nested layouts · streamed loading states · error and 404 pages · SSR · islands hydration · signals · <code>#[server]</code> functions · static site generation · Tailwind CSS</td></tr>
<tr><td><b>Realtime</b></td><td>WebSockets · Server-Sent Events · static files with ETag / 304</td></tr>
<tr><td><b>Jobs</b></td><td>Queues backed by memory, database or Redis · retries with backoff · cron scheduler</td></tr>
<tr><td><b>Mail</b></td><td>SMTP (STARTTLS / TLS) · Jinja templates · attachments · in-memory mailer for tests</td></tr>
<tr><td><b>Storage</b></td><td>Local disk · Amazon S3 · Cloudflare R2 · presigned URLs (SigV4)</td></tr>
<tr><td><b>Multi-tenancy</b></td><td>Subdomain resolution · per-tenant column scoping or database-per-tenant</td></tr>
<tr><td><b>Configuration</b></td><td><code>.env</code> + <code>chyabrung.toml</code> · environments · <code>${VAR:-default}</code> interpolation · structured <code>tracing</code> logs (JSON in production)</td></tr>
<tr><td><b>CLI</b></td><td><code>chy new</code> · <code>dev</code> (hot reload) · <code>build</code> (CSS, WASM, static export) · <code>make:*</code> generators · <code>migrate</code> · <code>db:seed</code> · <code>key:generate</code> · <code>deploy</code> (systemd + Nginx + Let's Encrypt)</td></tr>
<tr><td><b>Testing</b></td><td>In-process <code>TestClient</code> with a cookie jar · fluent assertions · in-memory test databases</td></tr>
</table>

### Cargo features

Enable only what you need — or everything with `full`.

| Feature | Enables |
|---|---|
| `macros` *(default)* | `#[get]` and friends, `#[derive(Validate)]`, `#[derive(Model)]` |
| `sqlite` · `postgres` · `mysql` | the database layer with that driver |
| `redis` | Redis cache, and the Redis job queue with `jobs` |
| `auth` | sessions, JWT, Argon2, guards, CSRF, OAuth |
| `ui` | Leptos SSR, file-based routing, islands, server functions |
| `jobs` · `jobs-db` | background queues and the cron scheduler |
| `mail` | SMTP with templates |
| `storage` | local, S3 and R2 file storage |
| `tenancy` | subdomain multi-tenancy |
| `full` | all of the above |

## Performance

Median in-process dispatch time per request against Axum 0.8 on identical
apps (AMD Ryzen 7 7735HS, release build):

| Case | Chyabrung | Axum | |
|---|---:|---:|---|
| Plaintext `GET /` | **585 ns** | 935 ns | 1.6× faster |
| JSON `GET /json` | **768 ns** | 1.45 µs | 1.9× faster |
| Path param `GET /users/42` | **911 ns** | 1.31 µs | 1.4× faster |
| Route #50 of 53 | **808 ns** | 1.15 µs | 1.4× faster |

Over real HTTP both frameworks sustain ~130k req/s on loopback, where the load
generator saturates first. Full methodology, the 404 trade-off and
reproduction steps are in [docs/benchmarks.md](docs/benchmarks.md).

## Examples

| Example | Shows | Run |
|---|---|---|
| [`hello`](examples/hello) | Routing, state, database, JSON | `cargo run -p hello` |
| [`rest-api`](examples/rest-api) | JSON API with JWT auth and validation | `cargo run -p rest-api` |
| [`fullstack-app`](examples/fullstack-app) | SSR pages, islands, server functions | `cargo run -p fullstack-app --bin fullstack` |
| [`saas-multitenant`](examples/saas-multitenant) | Subdomain tenancy, roles, queued mail | `cargo run -p saas-multitenant` |

## Architecture

Chyabrung is a Cargo workspace. Most apps depend only on the `chyabrung`
facade crate, which re-exports everything behind feature flags.

| Crate | Purpose |
|---|---|
| [`chyabrung`](https://crates.io/crates/chyabrung) | Facade crate: prelude and feature flags |
| [`chyabrung-core`](https://crates.io/crates/chyabrung-core) | Server, router, extractors, middleware, config |
| [`chyabrung-macros`](https://crates.io/crates/chyabrung-macros) | `#[get]`, `#[derive(Validate)]`, `#[derive(Model)]`, `#[server]`, `file_routes!` |
| [`chyabrung-db`](https://crates.io/crates/chyabrung-db) | Query builder, models, migrations, seeders, cache |
| [`chyabrung-auth`](https://crates.io/crates/chyabrung-auth) | Sessions, JWT, Argon2, guards, CSRF, OAuth |
| [`chyabrung-ui`](https://crates.io/crates/chyabrung-ui) | Pages, SSR, streaming, islands, server functions, SSG |
| [`chyabrung-jobs`](https://crates.io/crates/chyabrung-jobs) | Queues and scheduler |
| [`chyabrung-mail`](https://crates.io/crates/chyabrung-mail) | SMTP and templates |
| [`chyabrung-storage`](https://crates.io/crates/chyabrung-storage) | Local, S3, R2 |
| [`chyabrung-testing`](https://crates.io/crates/chyabrung-testing) | `TestClient` and fakes |
| [`chyabrung-cli`](https://crates.io/crates/chyabrung-cli) | The `chy` command-line tool |

## Documentation

Guides for every feature live in [docs/](docs/README.md):

- **Backend** — [Routing](docs/routing.md) · [Extractors](docs/extractors.md) · [Middleware](docs/middleware.md) · [Configuration](docs/configuration.md) · [Realtime](docs/realtime.md)
- **Data** — [Database](docs/database.md) · [Migrations](docs/migrations.md) · [Cache](docs/cache.md)
- **Security** — [Validation](docs/validation.md) · [Authentication](docs/auth.md)
- **Frontend** — [Pages, islands and server functions](docs/frontend.md)
- **Services** — [Jobs](docs/jobs.md) · [Mail](docs/mail.md) · [Storage](docs/storage.md) · [Multi-tenancy](docs/tenancy.md)
- **Tooling** — [CLI](docs/cli.md) · [Testing](docs/testing.md) · [Deployment](docs/deployment.md)

## Contributing

Contributions are welcome — bug reports, documentation, examples and code.
Please open an [issue](https://github.com/Chyabrung/chyabrung/issues) to discuss
larger changes before sending a pull request.

```sh
git clone https://github.com/Chyabrung/chyabrung && cd chyabrung
cargo test --workspace --all-features
cargo clippy --workspace --all-targets --all-features
cargo bench -p chyabrung-benches
```

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT License ([LICENSE-MIT](LICENSE-MIT))

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in Chyabrung by you, as defined in the Apache-2.0 license, shall be
dual licensed as above, without any additional terms or conditions.

