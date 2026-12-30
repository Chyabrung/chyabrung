# Features

Everything Chyabrung includes, how to switch subsystems on with Cargo features, and how the workspace is organised.

## What you get

<table>
<tr><th>Area</th><th>What you get</th></tr>
<tr><td><b>HTTP core</b></td><td>App builder · HTTP/1.1 + HTTP/2 (h2c) · graceful shutdown · <code>IntoResponse</code> for strings, <code>Json</code>, <code>Html</code>, status codes, tuples, <code>Redirect</code> and cookies · structured JSON errors · developer error pages</td></tr>
<tr><td><b>Routing</b></td><td>All HTTP methods · one line per route in <code>routes/web.rs</code> and <code>routes/api.rs</code> · <code>{id}</code> and <code>{*rest}</code> parameters · groups with prefix, middleware and names · named routes with <code>UrlFor</code> · <code>#[controller]</code> controllers and <code>route.resource(...)</code> · automatic 404 / 405 / HEAD / OPTIONS</td></tr>
<tr><td><b>API docs</b></td><td>OpenAPI 3.1 generated from routes, handler signatures and <code>requests/</code> / <code>models/</code> types · validation rules as schema constraints · Swagger UI at <code>/docs</code></td></tr>
<tr><td><b>Extractors</b></td><td><code>Path</code> · <code>Query</code> · <code>Json</code> · <code>Form</code> · <code>State</code> · <code>Headers</code> · <code>Cookies</code> · <code>Multipart</code> uploads · <code>Extension</code> · models straight from the URL (<code>post: Post</code>) · validated request types (<code>input: PostRequest</code>) · services (<code>db: Db</code>, <code>jwt: Jwt</code>)</td></tr>
<tr><td><b>Middleware</b></td><td>Plain <code>next(req)</code> functions · logger · CORS · rate limiting · request IDs · timeouts · secure headers</td></tr>
<tr><td><b>Performance</b></td><td>Brotli and gzip compression · <code>ETag</code> / <code>304</code> · versioned files that browsers keep for a year · queries that repeat or are slow are shown in the terminal with the fix · <code>chy optimize</code></td></tr>
<tr><td><b>Database</b></td><td>Fluent query builder (joins, aggregates, pagination) · <code>#[model]</code> with relationships, eager loading, timestamps and soft deletes · transactions · migrations · seeders · factories · PostgreSQL, MySQL and SQLite</td></tr>
<tr><td><b>Cache</b></td><td>Memory, file, database, Redis, Memcached or failover stores · <code>put</code> / <code>get</code> / <code>remember</code> / <code>flexible</code> / counters · per-request memo · atomic locks · shared rate limits</td></tr>
<tr><td><b>Auth & security</b></td><td>Argon2id hashing · cookie sessions with flash data · JWT · API tokens users can revoke · <code>Auth</code> extractor · guards · roles and wildcard permissions · <code>#[policy]</code> authorization · CSRF · two-factor codes and recovery codes · Google and GitHub OAuth (PKCE)</td></tr>
<tr><td><b>Validation</b></td><td><code>#[derive(Validate)]</code> with over 70 rules for text, numbers, dates, passwords, files, lists, other fields and the database → 422 with per-field messages</td></tr>
<tr><td><b>Localization</b></td><td>texts in <code>lang/*.toml</code> · <code>{{ t("welcome") }}</code> in views and <code>t!("welcome")</code> in Rust · plural forms · the visitor's language from a cookie or the browser · translated validation messages</td></tr>
<tr><td><b>Views</b></td><td>HTML in <code>views/*.chy.rs</code> · <code>view("name", data! { ... })</code> · layouts, includes and components · forms with messages and typed values · error pages · navigation without page reloads, in a layout that stays · slow parts sent after the page · updates of a part of a page, search as you type, infinite scroll and live updates, also across servers · toasts · dark mode · components with <code>chy add ui</code> · images in several sizes · installable apps · tags for search engines, <code>sitemap.xml</code> and <code>robots.txt</code> · edits show without a rebuild</td></tr>
<tr><td><b>Rust in the browser</b></td><td><code>&lt;script lang="rust"&gt;</code> in any view · elements, events, timers and requests · compile errors with the line of the view</td></tr>
<tr><td><b>Realtime</b></td><td>WebSockets · Server-Sent Events · static files with ETag / 304</td></tr>
<tr><td><b>Dates and strings</b></td><td><code>now().plus(1.week())</code> · timezones · <code>for_humans()</code> · date rules and view filters · a clock tests can move · <code>"Hello World".slug()</code>, <code>plural()</code>, <code>limit()</code> and 50 more</td></tr>
<tr><td><b>Jobs</b></td><td>Queues backed by memory, database or Redis · retries with backoff · failed job commands · crash recovery · cron scheduler that can run on one server</td></tr>
<tr><td><b>HTTP client</b></td><td><code>client::get(url).await?</code> · JSON, forms and file uploads · timeouts · retries with backoff · concurrent requests · streaming and server-sent events · fakes for tests</td></tr>
<tr><td><b>Mail</b></td><td>SMTP (STARTTLS / TLS) · Jinja templates · attachments · in-memory mailer for tests</td></tr>
<tr><td><b>Storage</b></td><td><code>storage::put(path, data).await?</code> · local disk, Amazon S3, Cloudflare R2 · uploads and downloads · temporary URLs · streaming · fakes for tests</td></tr>
<tr><td><b>Multi-tenancy</b></td><td>Subdomain resolution · per-tenant column scoping or database-per-tenant</td></tr>
<tr><td><b>Configuration</b></td><td><code>.env</code> + <code>chyabrung.toml</code> · environments · <code>${VAR:-default}</code> interpolation · structured <code>tracing</code> logs (JSON in production)</td></tr>
<tr><td><b>CLI</b></td><td><code>chy new</code> · <code>dev</code> (hot reload) · <code>build</code> (CSS, WASM, static export) · <code>make:*</code> generators · <code>make:resource</code> (model to test in one command) · <code>migrate</code> · <code>db:seed</code> · <code>key:generate</code> · <code>down</code> / <code>up</code> (maintenance mode) · <code>routes</code> · <code>check</code> (mistakes in views, with file and line) · <code>optimize</code> · <code>doctor</code> · <code>docker</code> · <code>deploy</code> to Docker, your own server, AWS or Cloudflare, with health checks and <code>deploy:rollback</code></td></tr>
<tr><td><b>Testing</b></td><td>In-process <code>TestClient</code> with a cookie jar · fluent assertions · in-memory test databases</td></tr>
</table>

## Cargo features

Enable only what you need — or everything with `full`.

| Feature | Enables |
|---|---|
| `macros` *(default)* | `#[controller]`, `#[derive(Validate)]`, `#[model]`, `#[derive(ToSchema)]` |
| `postgres` · `mysql` · `sqlite` | the database layer with that driver |
| `redis` | Redis cache, and the Redis job queue with `jobs` |
| `auth` | sessions, JWT, Argon2, guards, policies, CSRF, OAuth |
| `jobs` · `jobs-db` | background queues and the cron scheduler |
| `mail` | SMTP with templates |
| `storage` | files on disk, S3 and R2: uploads, downloads, temporary URLs |
| `http-client` | requests to other services and APIs |
| `tenancy` | subdomain multi-tenancy |
| `full` | all of the above |

## Architecture

Chyabrung is a Cargo workspace. Most apps depend only on the `chyabrung`
facade crate, which re-exports everything behind feature flags.

| Crate | Purpose |
|---|---|
| [`chyabrung`](https://crates.io/crates/chyabrung) | Facade crate: prelude and feature flags |
| [`chyabrung-core`](https://crates.io/crates/chyabrung-core) | Server, router, extractors, middleware, config, HTTP client |
| [`chyabrung-macros`](https://crates.io/crates/chyabrung-macros) | `#[controller]`, `#[derive(Validate)]`, `#[model]` |
| [`chyabrung-db`](https://crates.io/crates/chyabrung-db) | Query builder, models, migrations, seeders, cache |
| [`chyabrung-auth`](https://crates.io/crates/chyabrung-auth) | Sessions, JWT, Argon2, guards, CSRF, OAuth |
| [`chyabrung-browser`](https://crates.io/crates/chyabrung-browser) | What Rust scripts in views can use |
| [`chyabrung-jobs`](https://crates.io/crates/chyabrung-jobs) | Queues and scheduler |
| [`chyabrung-mail`](https://crates.io/crates/chyabrung-mail) | SMTP and templates |
| [`chyabrung-storage`](https://crates.io/crates/chyabrung-storage) | Local, S3, R2 |
| [`chyabrung-testing`](https://crates.io/crates/chyabrung-testing) | `TestClient` and fakes |
| [`chyabrung-cli`](https://crates.io/crates/chyabrung-cli) | The `chy` command-line tool |

For speed measurements, see [benchmarks](benchmarks.md).
