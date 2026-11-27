# Chyabrung 🥁

**Build with rhythm.** A fullstack web framework for Rust, named after the
traditional Limbu drum.

One framework for your backend, your API and your frontend:

- a fast HTTP/1.1 + HTTP/2 core on Tokio and Hyper,
- an expressive ORM with migrations,
- authentication,
- server-rendered pages with interactive islands,
- background jobs, mail and file storage,
- multi-tenancy,
- and a CLI that scaffolds, runs, builds and deploys.

```rust
use chyabrung::prelude::*;

#[derive(Serialize, Deserialize)]
struct User { id: i64, name: String }

async fn home() -> &'static str { "Hello from Chyabrung 🥁" }

async fn show_user(Path(id): Path<i64>, State(db): State<Db>) -> Result<Json<User>> {
    let user = db.table("users").find(id).await?;      // 404 JSON if missing
    Ok(Json(user))
}

#[tokio::main]
async fn main() {
    App::new()
        .state(Db::connect_env().await)
        .middleware(logger())
        .get("/", home)
        .group("/api/v1", |r| r.get("/users/:id", show_user))
        .listen("0.0.0.0:3000")
        .await;
}
```

## Quick start

```sh
git clone https://github.com/Chyabrung/chyabrung && cd chyabrung
cargo install --path crates/cli          # the `chy` command

chy new my-blog --template blog          # or: api, saas
cd my-blog
chy migrate && chy db:seed
chy dev                                  # http://127.0.0.1:3000 with hot reload
```

Or run an example from this repository:

```sh
cargo run -p hello                       # http://127.0.0.1:3000, /api/v1/users/1
cargo run -p rest-api                    # JSON API with JWT auth
cargo run -p fullstack-app --bin fullstack   # SSR pages, islands, server functions
cargo run -p saas-multitenant            # subdomain tenancy, roles, queued mail
```

## Features

| area | what you get |
|------|--------------|
| **Core** | App builder · HTTP/1.1 + HTTP/2 (h2c) · graceful shutdown · `IntoResponse` for strings, `Json`, `Html`, status codes, tuples, `Redirect`, cookies · clean JSON errors · dev error pages |
| **Routing** | GET/POST/PUT/PATCH/DELETE/any · `:params` and `*wildcards` · groups and prefixes · named routes and `UrlFor` · `#[get("/path")]` attributes · 404/405/HEAD/OPTIONS handling |
| **Extractors** | `Path` · `Query` · `Json` · `Form` · `State` · `Headers` · `Cookies` · `Multipart` uploads · `Extension` · `Valid<T>` |
| **Middleware** | `next(req)` functions · logger · CORS · gzip/deflate · rate limiting · request IDs · timeouts · secure headers |
| **Config** | `.env` + `chyabrung.toml` · environments · `${VAR:-default}` · structured `tracing` logs (JSON in production) |
| **Realtime** | WebSockets · Server-Sent Events · static files with ETag/304 |
| **Database** | query builder (`where_`, joins, `paginate`, aggregates…) · `#[derive(Model)]` with `has_many`/`has_one`/`belongs_to`/many-to-many, eager loading, timestamps, soft deletes · transactions · migrations (Rust schema builder or SQL) · seeders · factories · PostgreSQL / MySQL / SQLite |
| **Cache** | memory or Redis · `get`/`set`/`remember`/`increment` |
| **Auth** | Argon2id · cookie sessions with flash data · HS256 JWT · `Auth` extractor · guards · roles and wildcard permissions · CSRF · Google and GitHub OAuth (PKCE) |
| **Validation** | `#[derive(Validate)]`: `required`, `email`, `url`, `min`, `max`, `length`, `regex`, `custom`, `nested` → 422 with per-field messages |
| **Frontend** | built on Leptos · file-based routing (`app/users/[id]/page.rs` → `/users/:id`) · layouts · streamed loading · error and 404 pages · SSR · islands hydration · signals · `#[server]` functions · SSG · Tailwind |
| **Jobs** | queues (memory, database, Redis) with retries and backoff · cron scheduler |
| **Mail** | SMTP (STARTTLS/TLS) · Jinja templates · attachments · memory mailer for tests |
| **Storage** | local disk · S3 · Cloudflare R2 · presigned URLs (SigV4) |
| **Multi-tenancy** | subdomain resolution · per-tenant column scoping or database-per-tenant |
| **CLI** | `chy new` · `dev` (hot reload) · `build` (CSS, WASM, static export) · `make:*` · `migrate` · `db:seed` · `key:generate` · `deploy` (systemd + Nginx + Let's Encrypt) |
| **Testing** | in-process `TestClient` with a cookie jar · fluent assertions · in-memory test databases |

Heavy features sit behind Cargo features, so the core stays lean:

```toml
chyabrung = { version = "0.1", features = ["sqlite", "auth", "ui", "jobs-db", "mail", "storage", "tenancy"] }
# or: features = ["full"]
```

## Workspace

```
crates/
  framework/   chyabrung            facade crate: prelude and feature flags
  core/        chyabrung-core       server, router, extractors, middleware, config
  macros/      chyabrung-macros     #[get], #[derive(Validate)], #[derive(Model)], #[server], file_routes!
  db/          chyabrung-db         query builder, models, migrations, seeders, cache
  auth/        chyabrung-auth       sessions, JWT, Argon2, guards, CSRF, OAuth
  ui/          chyabrung-ui         pages, SSR, streaming, islands, server functions, SSG
  jobs/        chyabrung-jobs       queues and scheduler
  mail/        chyabrung-mail       SMTP and templates
  storage/     chyabrung-storage    local, S3, R2
  testing/     chyabrung-testing    TestClient and fakes
  cli/         chyabrung-cli        the `chy` binary
examples/      hello · rest-api · fullstack-app · saas-multitenant
crates/cli/templates/  api · blog · saas    (used by `chy new`)
benches/       criterion benches and oha load tests vs Axum
docs/          guides for every feature
```

## Documentation

See [docs/](docs/README.md), starting with [Getting started](docs/getting-started.md).

## Performance

See [docs/benchmarks.md](docs/benchmarks.md) for methodology and results
against Axum. To reproduce:

```sh
cargo bench -p chyabrung-benches                 # in-process dispatch
./benches/load.sh                                # HTTP load test with oha (load.ps1 on Windows)
```

## Development

```sh
cargo build --workspace
cargo test --workspace --all-features
cargo clippy --workspace --all-targets --all-features
```

## License

Licensed under either of [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
