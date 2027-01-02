# The `chy` CLI

```sh
cargo install chyabrung-cli
chy --help
```

| command | description |
|---------|-------------|
| `chy new <app> [--chyabrung-path DIR]` | scaffold an app (with `.env`, a fresh `APP_KEY`, tests) |
| `chy add <feature>... [--list]` | turn on framework features in `Cargo.toml` (e.g. `chy add auth postgres`), adding `chyabrung-testing` for `testing`; `mail` also creates `src/mail/`, `templates/mail/layout.html` and the `MAIL_*` settings, `storage` creates `src/config/filesystems.rs`, `react` sets up [React components](react.md), and `tenancy` asks how to keep your [tenants](tenancy.md) apart (`--by column` or `--by database` answers it) |
| `chy dev [--turbo] [--features ..] [--reload-port 35729]` | build, run, watch `src/ views/ templates/ migrations/ public/`, rebuild, restart and [update the page in the browser](views.md#development-and-production) without losing its state (changes in `views/`, `templates/` and `public/` need no rebuild); runs Tailwind in watch mode and builds the Rust scripts and React components of views; `--turbo` rebuilds faster ([below](#faster-rebuilds)) |
| `chy test [name] [--coverage] [--update-snapshots] [--release] [--features ..] [-- args]` | run the app's tests, or only those whose name contains `name`; `--coverage` shows how much of the code they cover, `--update-snapshots` saves [snapshots](testing-snapshots.md) again and `--release` is for [load tests](testing-load.md) ([Testing](testing.md#running-tests)) |
| `chy build [--release] [--static] [--scripts]` | minified CSS, Rust scripts (`dist/rust`), React components (`dist/react`), compressed files (`dist/compressed`), release binary (always optimized, `--release` only spells it out); `--static` pre-renders to `dist/site`; `--scripts` leaves out the CSS and the binary |
| `chy make:model Post [--fields "title,body:text"] [-m]` | `src/models/post.rs` with those columns (+ the migration that creates its table with `-m`) |
| `chy make:resource Comment [--fields "body:text,post_id:int"]` | model, migration, request, `#[controller]`, route in `src/routes/api.rs` and a test |
| `chy make:auth` | an API for register, login, password reset, email verification, devices and tokens for mobile apps, with a test ([Authentication](auth.md#a-login-api-in-one-command)) |
| `chy make:controller PostController` | a `#[controller]` with `index`, `store`, `show`, `update` and `destroy`; with its address if the app uses [`controllers!()`](routing.md#add-controllers-automatically) |
| `chy make:migration create_posts_table` | `migrations/<timestamp>_create_posts_table.rs` with `up` / `down` (pre-filled for `create_*_table` and `add_*_to_*_table`; `add_bio_and_city_to_users_table` adds two columns) |
| `chy make:search posts -c title,body` | migration that adds the full-text search index for your database ([Database](database.md#full-text-search)) |
| `chy make:middleware EnsureAdmin` | middleware skeleton |
| `chy make:policy Post` | `src/policies/post.rs`: who may view, create, update and delete a post ([Authorization](authorization.md)) |
| `chy make:service Payment` | `src/services/payment_service.rs`: business logic that several controllers share ([below](#services)) |
| `chy make:repository Post` | `src/repositories/post_repository.rs`: the queries of a model in one place ([Patterns](architecture-patterns.md#repository)) |
| `chy make:module Orders [--fields "title,total:int"] [--repository]` | everything about one subject in `src/modules/orders/`, with migration, routes and a test ([Modules](architecture-modules.md)) |
| `chy make:job SendWelcomeEmail` | `src/jobs/send_welcome_email.rs`, and the first time the `jobs` feature ([Jobs](jobs.md)) |
| `chy make:notification OrderShipped` | `src/notifications/order_shipped.rs`, and the first time the table ([Notifications](notifications.md)) |
| `chy make:plugin Reports` | the crate `plugins/reports/`, added to your app: a part that other apps can use too ([Plugins](plugins.md)) |
| `chy make:mail OrderShipped` | `src/mail/order_shipped.rs` (the email) and `templates/mail/order_shipped.html` (its design) ([Mail](mail.md)) |
| `chy make:api-tokens` | API tokens that users make and revoke: migration, routes, and a page or a controller (see [API tokens](api-tokens.md)) |
| `chy make:lang ne` | a language file with the texts to translate (see [Localization](localization.md)) |
| `chy make:two-factor` | two-factor authentication: migration, routes, and pages or a controller (see [Two-factor](two-factor.md)) |
| `chy make:passkeys` | login with a fingerprint or face: migration, routes, and pages or a controller (see [Passkeys](passkeys.md)) |
| `chy make:view posts.index` | `views/posts/index.chy.rs`, and `views/layouts/app.chy.rs` when missing |
| `chy make:live TodoList` | a [live page](live.md): `src/live/todo_list.rs` and `views/live/todo_list.chy.rs` |
| `chy make:react Chart` | a [React component](react.md): `views/react/Chart.jsx` |
| `chy make:messages` | `src/messages.rs`: questions and events between [services](services.md) |
| `chy make:schedule` | `src/schedule.rs`: tasks that run at certain times ([Scheduling](scheduling.md)) |
| `chy make:seeder users` | `database/seeds/users.sql` |
| `chy db:migrate` | run the pending migrations in `migrations/` ([Migrations](migrations.md)) |
| `chy db:rollback [--step N]` | undo the last batch, or the last `N` |
| `chy db:status` | list applied and pending migrations |
| `chy db:migrate --tenants` | the same for the database of every [tenant](tenancy.md#a-database-for-each-tenant); `db:status` and `db:rollback` too |
| `chy tenant:create acme [--name "Acme Inc."]` | add a [tenant](tenancy.md#set-it-up), and create its database if each tenant has one |
| `chy db:fresh [--force]` | drop every table, then run all migrations |
| `chy db:refresh [--force]` | undo every migration with its `down`, then run them all again |
| `chy db:seed` | `database/seeds/*.sql`, then `src/bin/seed.rs` if present |
| `chy cache:clear [store]` | empty the cache (default: the `CACHE_STORE` store) ([Cache](cache.md)) |
| `chy cache:prune [store]` | remove expired values from the cache now |
| `chy queue:failed` / `queue:retry <id>\|all` / `queue:forget <id>` / `queue:flush` | list, run again or delete the jobs that ran out of attempts; `--redis` for the Redis queue ([Jobs](jobs.md#failed-jobs)) |
| `chy schedule:list` / `schedule:run <task>` | every scheduled task with its next run, or run one now ([Scheduling](scheduling.md#see-and-try)) |
| `chy key:generate [--show]` | write a random `APP_KEY` to `.env` |
| `chy down [-m "msg"] [--retry 60] [--secret s] [--allow IP]` | maintenance mode: a 503 "back soon" page ([below](#maintenance-mode)) |
| `chy up` | end maintenance mode |
| `chy upgrade [--major]` | move this app to the chyabrung version matching `chy` (edits `Cargo.toml`, also of the plugins in `plugins/`, and updates `Cargo.lock`); a new major version only with `--major` |
| `chy self-update` | install the latest `chy`, even while another `chy dev` is running |
| `chy routes [--json] [--features ..]` | table of every route: method, path, handler, name and middleware |
| `chy check [--json] [--features ..]` | find mistakes in the views without opening every page: syntax, missing views, unknown filters, functions and routes |
| `chy inspect [--json]` | what the app is made of: settings, models, controllers, views, migrations... (reads the files, builds nothing) |
| `chy diagram er [--out FILE\|DIR] [--no-open]` | your tables and how they belong together, as a picture; install it once with `chy add diagram` ([Diagrams](diagrams.md)) |
| `chy diagram routes [--out FILE\|DIR] [--no-open] [--features ..]` | your routes, their middleware and their handlers, as a list and a picture ([Diagrams](diagrams.md#the-routes-of-your-app)) |
| `chy optimize` | find queries in loops, missing indexes, unused handlers and dependencies ([Performance](performance.md)) |
| `chy doctor` | check the setup: `APP_KEY`, database reachable, port free, tools installed |
| `chy mcp` | tools for AI agents: an MCP server that reads the documentation and your app ([AI agents](ai-agents.md)) |
| `chy docker [--force]` | `Dockerfile`, `.dockerignore` and `docker-compose.yml` (the app and the services it uses) |
| `chy deploy [--target docker\|vps\|aws\|cloudflare] [--dry-run]` | build, check, migrate and switch to the new version once it is healthy ([Deployment](deployment.md)) |
| `chy deploy:rollback [--to <release>] [--migrations <batches>]` | go back to an earlier release |
| `chy deploy:releases` | list the releases you can go back to |

The database commands use the app's own settings: `DB_CONNECTION` and the
other `DB_*` values in `.env`, or `DATABASE_URL`, or `[database] url` in
`chyabrung.toml` (see [Configuration](configuration.md#database-settings)). They support PostgreSQL, MySQL and SQLite.

Generators register new modules in the folder's `mod.rs` (for example
`src/models/mod.rs`). Add `mod models;` to your crate root once.

## Faster rebuilds

`chy dev --turbo` leaves out debug symbols. The first run compiles everything
once; after that each save rebuilds faster. Error messages still name the file and line, but a debugger
can't step through the app, so leave `--turbo` out when you need one.

## Services

`chy make:service Payment` writes `PaymentService` in `src/services/` and adds it to your
app in `src/lib.rs`. Take it in any handler:

```rust
async fn pay(State(payment): State<PaymentService>) -> Result<NoContent> {
    payment.handle().await?;
    Ok(NoContent)
}
```

## Staying up to date

```sh
chy self-update   # the newest chy
chy upgrade       # in each app: use the matching chyabrung version
```

Each app pins its own chyabrung version in `Cargo.toml` (`"0.4"` means any
0.4.x), so installing a new `chy` never changes your apps by itself. `chy dev`
tells you when an app is behind the CLI. `chy upgrade` changes the
version and the lockfile, not your code. It never moves an app to a new major version
(1 to 2) unless you add `--major`. See [Upgrading](upgrading.md) for the steps and
for what changed in each version.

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

## Checking views

A mistake in a view shows when somebody opens that page. `chy check` finds it before:

```text
src/routes/web.rs:14: there is no view `hme`. Did you mean `home`? (`chy make:view hme` creates it)
views/about.chy.rs:1: there is no view `layouts.main`. Did you mean `layouts.app`?
views/home.chy.rs:18: there is no route named `post`
views/posts/new.chy.rs:12: unexpected end of input, expected end of block
```

It looks at:

- the syntax of every view, and the Rust scripts in them
- the views named in `extends`, `include`, `import`, `view("…")` and `route.view(…)`,
  and the macros taken from them
- filters, functions and macros, with the ones you added to `Views`
- `route("…")`: the name, and whether all its parameters are given

It does not see whether a handler passes every value a view uses: open the page or
[test it](testing.md) for that.

The command ends with an error when something is wrong, so it fits before a commit or
in CI. It builds the app and starts it with `CHY_CHECK=1` up to `App::listen` (or
`serve`). No port is opened, and migrations do not run, so it needs no database unless `main()` reads from it.

## Listing routes

`chy routes` builds your app and runs it with `CHY_ROUTES=1`. When `main()`
reaches `App::listen` (or `serve`), the app prints its route table and exits
without opening a port. Migrations do not run:

```text
global middleware (every route): request_id, logger, cors

METHOD  PATH             HANDLER                NAME        MIDDLEWARE
GET     /                web::home              home        -
POST    /api/auth/login  AuthController::login  -           throttle
GET     /api/posts/{id}  PostController::show   posts.show  require_auth
```

Middleware that every route shares is listed once at the top. Middleware names
come from `Middleware::name()`, which defaults to the type or function name
(`Cors` → `cors`, `async fn audit` → `audit`). Override it to show something
more specific. `--json` prints the same data for scripts, with the handler of each route. Code in `main()` that
runs before `listen` still runs, so the app must be able to start (for
example, connect to its database).

## Checking your setup

`chy doctor` runs a set of checks and exits non-zero if any fail:

- `Cargo.toml` depends on `chyabrung`; `chyabrung.toml` parses
- `.env` exists; `APP_KEY` is set, decodes, and is at least 32 bytes
  (it is only required in production)
- the configured `app.host`:`app.port` is free
- the database answers within 5 seconds, and the [models match their tables](migrations.md#when-a-model-and-its-table-differ)
- `cargo` and `rustc`, plus Tailwind, the browser target for Rust
  scripts and the programs your `[deploy]` target needs

## Docker

`chy docker` writes three files for the app in the current directory:

- **`Dockerfile`**: a multi-stage build. BuildKit cache mounts keep the cargo
  registry and `target/` between builds, so a code change recompiles only your
  crate. Tailwind CSS (from `style/app.css`), Rust scripts and React components are built inside
  the image when the app has them. The runtime image is `gcr.io/distroless/cc-debian12:nonroot`
  (no shell, non-root, about 25 MB plus your binary), with `public/`,
  `views/`, `migrations/`, `chyabrung.toml`, a writable `storage/` and a
  [health check](deployment.md#health-check).
- **`.dockerignore`**: keeps `target/`, `.git`, `.env*`, local databases and
  build output out of the build context.
- **`docker-compose.yml`**: the app on port 8000 and the services it uses:
  PostgreSQL 17 with the `postgres` feature, Redis 7 with the `redis` feature,
  otherwise an SQLite file. Data lives in named volumes, and only the app's
  port is published.

```sh
chy docker
chy deploy --target docker     # build, check, migrate and start
```

`chy deploy` writes these files itself when they are missing; run `chy docker`
to change them first. Run it again with `--force` after adding a database or
Redis: without it, existing files are never overwritten. The settings come
from `.env.production` (see [Deployment](deployment.md#production-settings)).

## Adding features

Instead of editing `Cargo.toml` by hand, enable framework features with `chy add`:

```sh
chy add postgres auth   # several at once
chy add testing         # chyabrung-testing as a dev-dependency
chy add ui              # components for views, and dark mode
chy add pwa             # makes the app installable
chy add seo             # tags for search engines, sitemap.xml and robots.txt
chy add react           # React components in views
chy add tenancy         # many customers in one app; asks how to keep them apart
chy add diagram         # the tool behind `chy diagram`, for this computer
chy add --list          # everything you can add
```

Existing features and formatting are kept. The new crates download on your next build.

