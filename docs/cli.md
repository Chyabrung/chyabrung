# The `chy` CLI

```sh
cargo install chyabrung-cli
chy --help
```

| command | description |
|---------|-------------|
| `chy new <app> [--template api\|blog\|fullstack\|saas] [--chyabrung-path DIR]` | scaffold an app (with `.env`, a fresh `APP_KEY`, tests) |
| `chy add <feature>... [--list]` | turn on framework features in `Cargo.toml` (e.g. `chy add auth sqlite`), adding `chyabrung-testing` for `testing`; `mail` also creates `src/mail/`, `templates/mail/layout.html` and the `MAIL_*` settings |
| `chy dev [--features ..] [--reload-port 35729]` | build, run, watch `src/ views/ templates/ migrations/`, rebuild, restart and live-reload the browser (changes in `views/` and `templates/` only reload it); runs Tailwind in watch mode and compiles the Rust scripts of views |
| `chy build [--static] [--scripts]` | minified CSS, Rust scripts (`dist/rust`), release binary; `--static` pre-renders to `dist/site`; `--scripts` only compiles the scripts |
| `chy make:model Post [--fields "title,body:text"] [-m]` | `src/models/post.rs` with those columns (+ the migration that creates its table with `-m`) |
| `chy make:resource Comment [--fields "body:text,post_id:int"]` | model, migration, request, `#[controller]`, route in `src/routes/api.rs` and a test |
| `chy make:controller PostController` | a `#[controller]` with `index`, `store`, `show`, `update` and `destroy` |
| `chy make:migration create_posts_table` | `migrations/<timestamp>_create_posts_table.rs` with `up` / `down` (pre-filled for `create_*_table` and `add_*_to_*_table`) |
| `chy make:search posts -c title,body` | migration that adds the full-text search index for your database ([Database](database.md#full-text-search)) |
| `chy make:middleware EnsureAdmin` | middleware skeleton |
| `chy make:policy Post` | `src/policies/post.rs`: who may view, create, update and delete a post ([Authorization](authorization.md)) |
| `chy make:job SendWelcomeEmail` | job skeleton |
| `chy make:mail OrderShipped` | `src/mail/order_shipped.rs` (the email) and `templates/mail/order_shipped.html` (its design) ([Mail](mail.md)) |
| `chy make:two-factor` | two-factor authentication: migration, routes, and pages or a controller (see [Two-factor](two-factor.md)) |
| `chy make:view posts.index` | `views/posts/index.chy.rs`, and `views/layouts/app.chy.rs` when missing |
| `chy make:seeder users` | `database/seeds/users.sql` |
| `chy migrate` / `migrate:rollback [--step N]` / `migrate:status` / `migrate:fresh` | SQL migrations in `migrations/` |
| `chy db:seed` | `database/seeds/*.sql`, then `src/bin/seed.rs` if present |
| `chy cache:clear [store]` | empty the cache (default: the `CACHE_STORE` store) ([Cache](cache.md)) |
| `chy cache:prune [store]` | remove expired values from the cache now |
| `chy key:generate [--show]` | write a random `APP_KEY` to `.env` |
| `chy down [-m "msg"] [--retry 60] [--secret s] [--allow IP]` | maintenance mode: a 503 "back soon" page ([below](#maintenance-mode)) |
| `chy up` | end maintenance mode |
| `chy upgrade` | move this app to the chyabrung version matching `chy` (edits `Cargo.toml`, updates `Cargo.lock`) |
| `chy self-update` | install the latest `chy`, even while another `chy dev` is running |
| `chy routes [--json] [--features ..]` | table of every route: method, path, name and middleware |
| `chy doctor` | check the setup: `APP_KEY`, database reachable, pending migrations, port free, tools installed |
| `chy docker [--force]` | `Dockerfile`, `.dockerignore` and `docker-compose.yml` (app + PostgreSQL + Redis) |
| `chy deploy [--dry-run]` | one-command VPS deploy ([Deployment](deployment.md)) |

The database commands use the app's own settings: `DB_CONNECTION` and the
other `DB_*` values in `.env`, or `DATABASE_URL`, or `[database] url` in
`chyabrung.toml` (see [Configuration](configuration.md#database-settings)). They support SQLite, PostgreSQL and MySQL.

Generators register new modules in the folder's `mod.rs` (for example
`src/models/mod.rs`). Add `mod models;` to your crate root once.

## Staying up to date

```sh
chy self-update   # the newest chy
chy upgrade       # in each app: use the matching chyabrung version
```

Each app pins its own chyabrung version in `Cargo.toml` (`"0.2"` means any
0.2.x), so installing a new `chy` never changes your apps by itself. `chy dev`
tells you when an app is behind the CLI. `chy upgrade` changes the
version and the lockfile; new template features, such as `.openapi(...)`,
stay opt-in.

`chy dev` stops the app it started whenever it ends: Ctrl-C, closing the
terminal or the IDE, or a crash. If the port is still taken, it says which
process holds it and how to stop it, before building anything.

## Maintenance mode

```sh
chy down -m "Upgrading the database, back in 10 minutes." --retry 600
#  ✓ the app is now in maintenance mode (503 "back soon" page)
#    bypass: open /k3J9xQ... once (e.g. http://127.0.0.1:2007/k3J9xQ...) to use the site normally
chy up
```

`chy down` writes `storage/framework/down`; run it in the app's folder on the
server (over SSH in production). While the file exists, every app built with
`App::new()` answers `503 Service Unavailable` within a second: a "back soon"
page for browsers, `{"error":{"code":"maintenance",...}}` for API clients, with
`Retry-After` when `--retry` is given. No restart is needed either way.

Who still gets through:

- anyone who opened the **bypass URL** (it sets a cookie for 12 hours). Pick it
  with `--secret`, or turn it off with `--no-secret`;
- **IP addresses** given with `--allow 203.0.113.7` (repeatable). Behind a
  proxy on the same machine (the Nginx from `chy deploy`), the visitor's
  address comes from `X-Real-IP`; for a proxy elsewhere add
  `Maintenance::new().trust_proxy(true)`;
- **logged-in admins**, and any other rule set in code;
- **paths** you keep up, such as health checks and webhooks.

```rust
use chyabrung::auth::has_role;
use chyabrung::maintenance::Maintenance;

App::new()
    .middleware(authenticate().jwt(jwt))      // runs first, so the user is known
    .maintenance(
        Maintenance::new()
            .allow(has_role("admin"))         // or has_permission("site.maintenance"), or any |req| rule
            .except("/health")
            .page(|state| format!("<h1>Back soon</h1><p>{}</p>", state.message.clone().unwrap_or_default())),
    );
```

The API starter already lets admins through. `App::bare()` (used in tests)
ignores the file unless you add `.maintenance(...)`, and
`.without_maintenance()` turns it off for an `App::new()` app.

## Listing routes

`chy routes` builds your app and runs it with `CHY_ROUTES=1`. When `main()`
reaches `App::listen` (or `serve`), the app prints its route table and exits
without opening a port:

```text
global middleware (every route): request_id, logger, cors

METHOD  PATH                NAME        MIDDLEWARE
GET     /                   home        -
POST    /api/auth/login     -           rate_limit
GET     /api/posts/{id}     posts.show  authenticate
```

Middleware that every route shares is listed once at the top. Middleware names
come from `Middleware::name()`, which defaults to the type or function name
(`Cors` → `cors`, `async fn audit` → `audit`). Override it to show something
more specific. `--json` prints the same data for scripts. Code in `main()` that
runs before `listen` still runs, so the app must be able to start (for
example, connect to its database).

## Checking your setup

`chy doctor` runs a set of checks and exits non-zero if any fail:

- `Cargo.toml` depends on `chyabrung`; `chyabrung.toml` parses
- `.env` exists; `APP_KEY` is set, decodes, and is at least 32 bytes
  (it is only required in production)
- the configured `app.host`:`app.port` is free
- the database answers within 5 seconds and no migrations are pending
- `cargo` and `rustc`, plus Tailwind, the browser target for Rust
  scripts and `ssh`/`scp` when the project uses them

## Docker

`chy docker` writes three files for the app in the current directory:

- **`Dockerfile`**: a multi-stage build. BuildKit cache mounts keep the cargo
  registry and `target/` between builds, so a code change recompiles only your
  crate. Tailwind CSS (from `style/app.css`) and Rust scripts are built inside
  the image when the app has them. The runtime image is `gcr.io/distroless/cc-debian12:nonroot`
  (no shell, non-root, about 25 MB plus your binary), with `public/`,
  `views/`, `migrations/`, `chyabrung.toml` and a writable `storage/`.
- **`.dockerignore`**: keeps `target/`, `.git`, `.env*`, local databases and
  build output out of the build context.
- **`docker-compose.yml`**: the app on port 8000, PostgreSQL 17 and Redis 7,
  with healthchecks so the app starts after both are ready. Data lives in named
  volumes, and only the app's port is published.

```sh
chy add postgres redis     # the drivers the compose file uses
chy docker
docker compose up --build
```

`APP_KEY` must be set in your shell or in the `.env` next to the compose
file. The Postgres password defaults to `chyabrung`; set `POSTGRES_PASSWORD`
for anything that isn't local. `chy docker` warns when the `postgres`/`redis`
features are off, when `path = ...` dependencies can't be seen by the build,
and when migrations use SQLite-only SQL. It refuses to overwrite existing
files unless you pass `--force`.

## Adding features

Instead of editing `Cargo.toml` by hand, enable framework features with `chy add`:

```sh
chy add sqlite auth     # several at once
chy add testing         # chyabrung-testing as a dev-dependency
chy add --list          # everything you can add
```

Existing features and formatting are kept. The new crates download on your next build.

