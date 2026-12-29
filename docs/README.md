# Chyabrung documentation 🥁

**Start here:** [Getting started](getting-started.md), a tutorial from `chy new` to `chy deploy`.

**Features:** [Feature list](features.md), Cargo features, examples and the crate map.

**Quick tour:** [Chyabrung at a glance](overview.md), short code examples of the API, HTML pages and Rust in the browser.

## Backend
- [Routing](routing.md): methods, params, groups, named routes, route attributes, controllers, responses
- [API docs](openapi.md): OpenAPI spec and Swagger UI generated from routes and types
- [Requests and extractors](extractors.md): Path, Query, Json, Form, State, Headers, Cookies, Multipart, uploads
- [Middleware](middleware.md): `next(req)`, logger, CORS, compression, rate limiting, request IDs, timeouts, secure headers
- [Configuration, errors and logging](configuration.md): `.env`, `chyabrung.toml`, environments, JSON errors, dev error pages, tracing
- [WebSockets, SSE and static files](realtime.md)

## Data
- [Database](database.md): query builder, models, relationships, transactions
- [Migrations, seeders and factories](migrations.md)
- [Cache](cache.md): `put`, `get`, `remember` and locks on memory, files, the database, Redis or Memcached

## Security
- [Validation](validation.md): request types with `#[derive(Validate)]`, taken as handler arguments
- [API resources](resources.md): how models look as JSON (`#[resource]`, `Resource<T>`, collections)
- [Authentication](auth.md): Argon2, sessions, JWT, guards, roles and permissions, CSRF, OAuth
- [Authorization](authorization.md): policies that say who may view, edit or delete a record
- [Two-factor authentication](two-factor.md): authenticator app codes and recovery codes

## Frontend
- [Views](views.md): pages in HTML (`.chy.rs`) with data, layouts, components, forms, error pages, and Rust scripts that run in the browser

## Background and extras
- [Jobs and scheduling](jobs.md)
- [Mail](mail.md)
- [File storage](storage.md): local, S3, Cloudflare R2
- [Multi-tenancy](tenancy.md)

## Tooling
- [CLI](cli.md)
- [Testing](testing.md)
- [Deployment](deployment.md)
- [Benchmarks](benchmarks.md)

## Project
- [Contributing](contributing.md): build, test, lint and benchmark the workspace
