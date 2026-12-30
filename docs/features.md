# Features

What Chyabrung gives you, and where to read more about each part.

## Web and APIs

| | |
|---|---|
| [Routing](routing.md) | One line per route, with groups, names, controllers and full resources. |
| [Reading requests](extractors.md) | Ask for what you need as a function argument: JSON, forms, uploads, or a model from the URL. |
| [Validation](validation.md) | Over 70 rules for forms and JSON, with a clear message for each field. |
| [Error handling](error-handling.md) | Return an error, and browsers get a page and API clients get JSON. |
| [Middleware](middleware.md) | Logging, CORS, timeouts and secure headers. Your own is a plain function. |
| [Rate limiting](rate-limiting.md) | One line on a route, or around anything in your code. |
| [API docs](openapi.md) | An OpenAPI page made from your routes and types. |
| [API resources](resources.md) | Choose what your JSON shows, and to whom. |
| [Realtime](realtime.md) | WebSockets and server-sent events. |

## Pages

| | |
|---|---|
| [Views](views.md) | HTML files with layouts, components and forms. Edits show without a rebuild. |
| [Interactive pages](interactive.md) | Live search, updates, dialogs, dark mode and toasts, with page changes that do not reload. |
| [Live pages](live.md) | `chy:click="add"` calls a Rust function on the server. No JavaScript, no reload. |
| [React components](react.md) | `{{ react("Chart", sales=sales) }}` in any view, built by `chy`. |
| [Rust in the browser](views.md#rust-scripts) | Write `<script lang="rust">` in any view. |
| [Search engines](seo.md) | Titles, link previews, a sitemap and `robots.txt`. |
| [Localization](localization.md) | Your texts and messages in the language of the visitor. |

## Data

| | |
|---|---|
| [Database](database.md) | PostgreSQL, MySQL or SQLite, with transactions and full-text search. |
| [Models](models.md) | A struct for each table, with [relationships](relationships.md), [casts](casts.md) and hooks. |
| [Query builder](query-builder.md) | Queries in Rust instead of SQL, the same on every database. |
| [Pagination](pagination.md) | `.paginate(page, 20)`, with links in views and JSON. |
| [Migrations](migrations.md) | Tables, written in Rust. |
| [Seeding](seeding.md) and [factories](factories.md) | Rows to start with, and fake data. |
| [Cache](cache.md) | Memory, files, database, [Redis](redis.md) or Memcached, with locks and counters. |
| [File storage](storage.md) | The same code for local disk, Amazon S3 and Cloudflare R2. |
| [Images](images.md) | Uploads that are checked, saved, and shown in the size each screen needs. |
| [Multi-tenancy](tenancy.md) | One app for many customers, each on their own subdomain. |

## Security

| | |
|---|---|
| [Login](auth.md) | Sessions, JWT, roles, and sign-in with Google or GitHub. |
| [Two-factor login](two-factor.md) | Codes from an app, and recovery codes. |
| [Passkeys](passkeys.md) | Log in with a fingerprint or face. |
| [API tokens](api-tokens.md) | Tokens your users can create and revoke. |
| [Authorization](authorization.md) | Policies that say who may do what. |

## Work in the background

| | |
|---|---|
| [Jobs](jobs.md) | Queues with retries. |
| [Concurrency](concurrency.md) | Several queries at once, work after the answer, and locks. |
| [Scheduling](scheduling.md) | `schedule.call(clean_up).daily()`, inside your app. |
| [Mail](mail.md) | Emails from templates, with attachments. |
| [HTTP client](http-client.md) | Calls to other services, with timeouts and retries. |
| [Nepali dates](bs-date.md) | Bikram Sambat built in: `BsDate::today()`, `{{ post.created_at\|bs_date }}`. |
| [Numbers and money](numbers.md) | `125000.money("NPR")`, and numbers in words, in English and Nepali. |
| [Dates](time.md) and [strings](strings.md) | Readable helpers like `now().plus(1.week())` and `"Hello World".slug()`. |

## Tools

| | |
|---|---|
| [The `chy` command](cli.md) | Creates apps, generates code, reloads while you work and finds mistakes in views. |
| [Configuration](configuration.md) | Settings from `.env` and `chyabrung.toml`, for each environment. |
| [Testing](testing.md) | Call your app in tests without a server, with a database in memory. |
| [Performance](performance.md) | Compressed files, HTTP/2, and hints for slow queries. |
| [AI agents](ai-agents.md) | A skill and an MCP server, so an AI assistant knows the framework. |
| [Deployment](deployment.md) | Docker, your own server, AWS or Cloudflare, with health checks and rollback. |

## Cargo features

Turn on only what your app uses, or everything with `full`.

| Feature | Turns on |
|---|---|
| `macros` | Controllers, models and validation. On by default |
| `postgres`, `mysql`, `sqlite` | The database, with that driver |
| `redis` | The Redis cache, and the Redis queue together with `jobs` |
| `auth` | Login, sessions, JWT, policies and CSRF |
| `passkeys` | Login with a fingerprint or face |
| `jobs`, `jobs-db` | Background jobs |
| `mail` | Emails |
| `storage` | Files on disk, S3 and R2 |
| `http-client` | Requests to other services |
| `tenancy` | Multi-tenancy by subdomain |
| `full` | All of the above |

## Architecture

Chyabrung is a Cargo workspace. Most apps depend only on the `chyabrung`
facade crate, which re-exports everything behind feature flags.

| Crate | Purpose |
|---|---|
| [`chyabrung`](https://crates.io/crates/chyabrung) | Facade crate: prelude and feature flags |
| [`chyabrung-core`](https://crates.io/crates/chyabrung-core) | Server, router, extractors, middleware, config, HTTP client |
| [`chyabrung-macros`](https://crates.io/crates/chyabrung-macros) | Macros for controllers, validation and models |
| [`chyabrung-db`](https://crates.io/crates/chyabrung-db) | Query builder, models, migrations, seeders, cache |
| [`chyabrung-auth`](https://crates.io/crates/chyabrung-auth) | Sessions, JWT, Argon2, guards, CSRF, OAuth |
| [`chyabrung-browser`](https://crates.io/crates/chyabrung-browser) | What Rust scripts in views can use |
| [`chyabrung-jobs`](https://crates.io/crates/chyabrung-jobs) | Background jobs |
| [`chyabrung-mail`](https://crates.io/crates/chyabrung-mail) | SMTP and templates |
| [`chyabrung-storage`](https://crates.io/crates/chyabrung-storage) | Local, S3, R2 |
| [`chyabrung-testing`](https://crates.io/crates/chyabrung-testing) | `TestClient` and fakes |
| [`chyabrung-cli`](https://crates.io/crates/chyabrung-cli) | The `chy` command-line tool |

For speed measurements, see [benchmarks](benchmarks.md).
