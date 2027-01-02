# Features

What Chyabrung gives you, and where to read more about each part.

## Web and APIs

| | |
|---|---|
| [Routing](routing.md) | One line per route, with groups, names, rules for parameters, API versions and controllers that add themselves. |
| [Reading requests](extractors.md) | Ask for what you need as a function argument: JSON, forms, uploads, or a model from the URL. |
| [Validation](validation.md) | Over 70 rules for forms and JSON, with a clear message for each field. |
| [Error handling](error-handling.md) | Return an error, and browsers get a page and API clients get JSON. |
| [Middleware](middleware.md) | Logging, CORS, timeouts and secure headers. Your own is a plain function. |
| [Rate limiting](rate-limiting.md) | One line on a route, or around anything in your code. |
| [Idempotency](idempotency.md) | An order or payment sent twice is made once. |
| [API docs](openapi.md) | An OpenAPI page made from your routes and types. |
| [GraphQL](graphql.md) | Models as GraphQL types, with their relations in one query each. |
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
| [Diagrams](diagrams.md) | `chy diagram` shows your tables and your routes as pictures. |
| [Seeding](seeding.md) and [factories](factories.md) | Rows to start with, and fake data. |
| [Cache](cache.md) | Memory, files, database, [Redis](redis.md) or Memcached, with locks and counters. |
| [File storage](storage.md) | The same code for local disk, Amazon S3 and Cloudflare R2. |
| [Images](images.md) | Uploads that are checked, saved, and shown in the size each screen needs. |
| [Multi-tenancy](tenancy.md) | One app for many customers, each on their own subdomain. |

## Security

| | |
|---|---|
| [Login](auth.md) | `chy make:auth`: register, login, password reset and email verification, with a list of devices and tokens for mobile apps. Also JWT, roles, and sign-in with Google or GitHub. |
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
| [Notifications](notifications.md) | Tell users something by email, on your site or through your own channel. |
| [HTTP client](http-client.md) | Calls to other services, with timeouts and retries. |
| [Nepali dates](bs-date.md) | Bikram Sambat built in: `BsDate::today()`, `{{ post.created_at\|bs_date }}`. |
| [Numbers and money](numbers.md) | `125000.money("NPR")`, and numbers in words, in English and Nepali. |
| [Dates](time.md) and [strings](strings.md) | Readable helpers like `now().plus(1.week())` and `"Hello World".slug()`. |

## Devices

| | |
|---|---|
| [MQTT](mqtt.md) | `mqtt.on("home/{room}/temperature", measured)`: handlers for the messages of devices, and live pages that show them. |
| [MQTT broker](mqtt-broker.md) | Your app can be the broker, with accounts, encryption, limits and [clusters](mqtt-cluster.md). |

## Several services

| | |
|---|---|
| [Microservices](services.md) | Services ask each other questions and send events, with the handlers and validation you know from routes. |
| [Message servers](services.md#choose-a-message-server) | Redis, NATS, RabbitMQ, Kafka or MQTT: one line in `.env`. |
| [gRPC](services-grpc.md) | Services in other languages, from a `.proto` file and without generated code. |

## Tools

| | |
|---|---|
| [The `chy` command](cli.md) | Creates apps, generates code, reloads while you work and finds mistakes in views. |
| [Configuration](configuration.md) | Settings from `.env` and `chyabrung.toml`, for each environment. |
| [Testing](testing.md) | Requests, databases, fakes, snapshots, WebSockets, load tests and a real browser, all from Rust. |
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
| `notifications` | Notifications by email, on your site and through your own channels |
| `storage` | Files on disk, S3 and R2 |
| `http-client` | Requests to other services |
| `tenancy` | Multi-tenancy by subdomain |
| `full` | All of the above |
| `mqtt` | [Devices over MQTT](mqtt.md): a client, a broker and handlers for topics. Not part of `full` |

## Architecture

How the parts work together, and which crate has what, is in the
[architecture overview](architecture.md).

For speed measurements, see [benchmarks](benchmarks.md).
