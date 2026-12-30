# Chyabrung documentation

**Start here:** [Getting started](getting-started.md), a tutorial from `chy new` to `chy deploy`. Already have an app? See [Upgrading](upgrading.md).

**Features:** [Feature list](features.md), Cargo features and the crate map.

**Quick tour:** [Chyabrung at a glance](overview.md), short code examples of the API, HTML pages and Rust in the browser.

## Backend
- [Routing](routing.md): methods, params, groups, named routes, route attributes, controllers, responses
- [API docs](openapi.md): OpenAPI spec and Swagger UI generated from routes and types
- [Requests and extractors](extractors.md): Path, Query, Json, Form, State, Headers, Cookies, Multipart, uploads
- [Middleware](middleware.md): `next(req)`, logger, CORS, rate limiting, request IDs, timeouts, secure headers
- [Error handling](error-handling.md): returning errors, error pages, your own error types, finding out what went wrong
- [Configuration and logging](configuration.md): `.env`, `chyabrung.toml`, environments, tracing
- [WebSockets, SSE and static files](realtime.md)
- [Performance](performance.md): compression, browser caching, repeated queries and `chy optimize`

## Data
- [Database](database.md): connections, raw SQL, transactions, full-text search
- [Query builder](query-builder.md): every method to read, add, change and delete rows
- [Pagination](pagination.md): lists in pages, page links in views, and pages in a JSON API
- [Migrations](migrations.md): tables and columns, written in Rust
- [Seeding](seeding.md): rows to start with, in SQL or Rust
- [Models](models.md): a struct for each table, soft deletes, scopes and hooks
- [Relationships](relationships.md): a post and its author, a user and their roles
- [Collections](collections.md): working with a list of models
- [Mutators and casts](casts.md): enums, JSON columns, values changed before they are saved
- [Serialization](serialization.md): models as JSON
- [Factories](factories.md): fake models for tests and seeding
- [Cache](cache.md): `put`, `get`, `remember` and locks on memory, files, the database, Redis or Memcached
- [Redis](redis.md): one server for the cache, jobs and live updates

## Security
- [Validation](validation.md): request types with `#[derive(Validate)]`, taken as handler arguments
- [API resources](resources.md): how models look as JSON (`#[resource]`, `Resource<T>`, collections)
- [Localization](localization.md): texts, plural forms and validation messages in several languages
- [Authentication](auth.md): Argon2, sessions, JWT, guards, roles and permissions, CSRF, OAuth
- [Authorization](authorization.md): policies that say who may view, edit or delete a record
- [API tokens](api-tokens.md): named tokens users make for their scripts and revoke
- [Two-factor authentication](two-factor.md): authenticator app codes and recovery codes
- [Passkeys](passkeys.md): log in with a fingerprint, a face or a PIN

## Frontend
- [Choosing a frontend](frontend.md): views, live pages, React, other libraries, or a frontend in its own project
- [Views](views.md): pages in HTML (`.chy.rs`) with data, layouts, components, forms, error pages, and Rust scripts that run in the browser
- [Interactive pages](interactive.md): updates of a part of a page, search as you type, infinite scroll, live updates, toasts, components, dark mode, images and installable apps
- [Search engines](seo.md): titles, descriptions, link previews, sitemap.xml and robots.txt
- [Live pages](live.md): `chy:click`, `chy:submit` and `chy:model` call Rust functions on the server, without JavaScript
- [React components](react.md): `{{ react("Chart", sales=sales) }}` in a view, with npm packages and TypeScript

## Background and extras
- [Dates and times](time.md): `now().plus(1.week())`, timezones, "3 days ago", and moving the clock in tests
- [Images](images.md): uploading, checking, showing, replacing and deleting pictures
- [Nepali dates](bs-date.md): Bikram Sambat (BS) with `BsDate::today()`, in English and Nepali
- [Numbers and money](numbers.md): commas, lakhs, rupees, and numbers and dates in words
- [Strings](strings.md): slugs, plurals, case, shortening, random tokens and ids
- [Rate limiting](rate-limiting.md): how often a client may call a route or do something
- [Scheduling](scheduling.md): code that runs every minute, every night or on Mondays at eight
- [Jobs](jobs.md): work in the background, with retries
- [Concurrency](concurrency.md): several things at once, work after the answer, and two visitors changing the same thing
- [Mail](mail.md)
- [HTTP client](http-client.md): requests to other services, with retries, streaming and test fakes
- [File storage](storage.md): uploads, downloads and temporary URLs, on disk, S3 or Cloudflare R2
- [Multi-tenancy](tenancy.md)

## Tooling
- [CLI](cli.md)
- [Testing](testing.md)
- [Deployment](deployment.md)
- [Benchmarks](benchmarks.md)
- [AI agents](ai-agents.md): a skill, the documentation as text and an MCP server, for building with an AI assistant

## Project
- [Contributing](contributing.md): build, test, lint and benchmark the workspace
