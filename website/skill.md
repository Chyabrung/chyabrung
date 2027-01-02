---
name: chyabrung
description: Build and change web apps with Chyabrung, the fullstack web framework for Rust. Use it when a project has `chyabrung` in its Cargo.toml, or when the user wants a new website, web app or API in Rust with Chyabrung.
---

# Building with Chyabrung

Chyabrung is a fullstack web framework for Rust: routes, HTML views, models,
login, jobs and deployment in one crate. Use what it has before adding another
crate or a JavaScript framework.

**Look it up.** Chyabrung is new, so do not guess names or arguments. The list of
all pages is https://chyabrung.com/llms.txt, and every page is Markdown at
`https://chyabrung.com/docs/<page>.md`. Read the page of a feature before using it.

## A new app

```sh
cargo install chyabrung-cli
chy new my-app
cd my-app
```

Set `DB_USERNAME` and `DB_PASSWORD` in `.env` (PostgreSQL), or ask the user to. Then:

```sh
chy db:migrate    # creates the database and its tables
chy dev           # http://127.0.0.1:2007, rebuilds on save
```

## Where things go

| | |
|---|---|
| `src/lib.rs` | the `App`: middleware, state, routes |
| `src/routes/web.rs`, `src/routes/api.rs` | URLs of pages, and of the JSON API under `/api` |
| `src/models/`, `src/controllers/`, `src/live/`, `src/jobs/` | made by the generators below |
| `views/**/*.chy.rs` | pages in HTML; despite the ending they hold HTML, not Rust |
| `views/layouts/app.chy.rs` | the frame around every page |
| `migrations/` | tables, in Rust |
| `public/` | files served at `/assets/...` |
| `style/app.css` | Tailwind source |
| `tests/` | tests |

## Generate, then edit

Generators register modules and routes, so run them instead of writing files by hand:

```sh
chy make:resource Post --fields "title,body:text"   # model, migration, controller, routes, test
chy make:model Tag --fields "name" -m               # model and migration
chy make:view posts.index                           # views/posts/index.chy.rs
chy make:live TodoList                              # a page whose buttons call Rust
chy make:react Chart                                # a React component, after `chy add react`
chy make:auth                                       # login API: register, login, password reset, email verification, devices, tokens for mobile apps
chy make:migration add_bio_and_city_to_users_table  # a migration that adds two columns
chy make:service Payment                            # rules that several handlers share
chy make:repository Post                            # the queries of a model in one place
chy make:module Orders --fields "title,total:int"   # a whole subject in src/modules/orders/
chy make:job SendInvoice                             # background work; turns on the `jobs` feature
chy make:notification OrderShipped                  # tell a user: email, list on the site, own channels
chy make:plugin Reports                             # a crate in plugins/ that other apps can use too
chy make:schedule
chy make:messages                                   # questions and events between services
chy add mail storage graphql redis                  # turn on more features
chy diagram er --out docs                           # the tables as docs/er.svg and docs/er.mmd, after `chy add diagram`
chy diagram routes --out docs                       # routes, middleware and handlers as docs/routes.svg and .mmd
```

`chy --help` lists the rest. `chy routes` shows every route with its handler and middleware.

## How code looks

Every file starts with `use chyabrung::prelude::*;`.

```rust
pub fn routes(route: &mut Route) {
    route.get("/", home).name("home");
    route.get("/posts/{id}", show).name("posts.show");
    route.get("/admin", admin).middleware(require_auth());
}

async fn home() -> Result<View> {
    let posts = Post::query().latest().limit(10).get().await?;
    Ok(view("home", data! { posts }))
}

async fn show(post: Post) -> View {
    view("posts.show", data! { post })
}
```

```rust
route.get("/users/{id}", show).where_number("id");   // other values: the next route that fits, or 404
route.get("/posts/{page?}", index);                  // Path(page): Path<Option<u64>>
route.version("1").deprecated("2027-01-01").sunset("2027-12-31").group(v1::routes);   // /v1/...
route.version("2").group(v2::routes);                // handlers can take `version: ApiVersion`
route.controllers(controllers!());                   // every #[controller(resource = "/posts")] in src/controllers
```

More rules: `where_alpha`, `where_alpha_numeric`, `where_uuid`, `where_ulid`, `where_in("status", ["open"])`
and `where_("slug", "[a-z-]+")`. If `src/routes/api.rs` uses `controllers!()`, do not add
`route.resource(...)` for a controller that has `resource`. It includes subfolders: when one of them
needs a login, name every folder, such as `controllers!("src/controllers/members")`.

A model as an argument is loaded from the URL, or the visitor gets a 404. A type
with `#[derive(Deserialize, Validate)]` as an argument is validated first. Return
`Result` and use `?`; errors become the right page or JSON.

Never query a relation in a loop; load it with the list:

```rust
let posts = Post::with(&["author", "comments.author"]).get().await?;       // fills post.author, post.comments
let posts = Post::query().with_query("comments", |q| q.latest().limit(3)).get().await?;   // 3 for each post
posts.load(&["author"]).await?;                                            // a list you have (`let mut posts`)
let users = User::query().with_count(&["posts"]).with_sum("posts", "views").get().await?; // posts_count, posts_sum_views
```

Fields for totals are `Option`s next to the relation: `posts_count: Option<i64>`, `posts_sum_views: Option<i64>`.
There are also `with_avg`, `with_min`, `with_max` and `with_exists`. `load_missing` loads only what is still empty.
A row that can belong to several models gets one field for each: `#[morph_to(name = "commentable")] pub post: Option<Post>`.

Totals need a type: `let cents: i64 = Order::query().sum("cents").await?;`. Use `String`
for a `DECIMAL` column, which keeps it exact (on SQLite, store cents in an `i64`). Field types
for the generators: string, text, int, float, decimal, bool, date, bs_date, timestamp, uuid, json.
In a model, a `uuid` column is a `Uuid` (`use chyabrung::str::Uuid;`) and a `binary` column a `Vec<u8>`.

Lengths of time can't be negative: write `now().minus(3.days())`; `(-3).days()` panics. Text lengths
(`take`, `limit`) count characters as people see them, so use `text.chars().take(255)` to fit a column.

A column that must never reach JSON or GraphQL, such as a password, gets
`#[serde(skip_serializing, default)]` on its field. Write both words: without
`default`, loading the model fails. `edit()` and `save()` still store the field.

Change a row with `edit`, which saves only the changed columns: `post.edit(|p| p.fill(&input)).await?`, or
`post.edit(|p| { p.published = true; Ok(()) }).await?`. `save()` writes every column and can undo what
another request just saved. Count with `db.table("posts").where_("id", id).increment("views", 1)`.
`create` ignores an `id` in the data; use `force_create` for trusted data. `user.roles().create(&input)`
also links the new role.

Writes that belong together go in `db.transaction(|tx| async move { ... }).await?`. A transaction inside
another one undoes only its own changes when it fails; return the error with `?` to undo everything.
On PostgreSQL, put a statement that may fail in a `tx.transaction(..)` of its own: after a failed statement
nothing of the transaction is saved, and it returns an error.

```html
{% extends "layouts.app" %}

{% block title %}Posts{% endblock %}

{% block content %}
    {% for post in posts %}
        <a href="/posts/{{ post.id }}">{{ post.title }}</a>
    {% else %}
        <p>No posts yet.</p>
    {% endfor %}
{% endblock %}
```

## GraphQL, services and repeated requests

```rust
route.graphql("/graphql", GraphQL::new(Query));              // `chy add graphql`; models: #[model(graphql)]
route.post("/orders", store).middleware(idempotency());      // a repeat with the same Idempotency-Key runs once

let total: i64 = service::ask("orders.total", data! { order: 7 }).await?;    // wait for an answer
service::emit("orders.paid", data! { order: 7 }).await?;                     // tell every service
```

Start with one app. Split it into services only when the user asks for it. They
reach each other through the server in `MESSAGES_URL`; without one, messages stay
inside the app. An event can arrive twice, so its handler must be able to run twice.

## Devices over MQTT

```rust
pub fn topics(mqtt: &mut Topics) {                                   // src/topics.rs, after `chy add mqtt`
    mqtt.on("home/{room}/temperature", measured);                    // a handler with Path, Json, State, mqtt::Message
    mqtt.on("orders/{id}", print_label).qos(2).group("printers");    // each message to one copy of the app
    mqtt.refresh("home/#", "rooms");                                 // live pages that listen to `rooms` load again
    mqtt.forward("alarm/#", "https://example.com/hooks/alarm");      // on to a web address
}

App::new().mqtt(Mqtt::new(topics::topics))                           // the broker in MQTT_URL, or `.broker(&broker)`

mqtt::publish("home/lamp", data! { on: true }).retain().await?;      // anywhere in the app
let answer = mqtt::ask("lamps/kitchen/status", "").await?;
mqtt::sse("home/#").await                                            // a route's answer; `mqtt::socket(ws, ..)` too
```

A broker inside the app: `Broker::new().listen("0.0.0.0:1883").account(Account::new("sensor").password(secret).publish("home/#")).start().await?`.
An account may do nothing until `publish`, `subscribe` or `topics` allows it. Never write its
password into the code. Outside the own computer use `listen_tls`. Browsers connect with
`route.get("/mqtt", mqtt::websocket)`. A message can arrive twice, so its handler must be able to run twice.

## Which page for what

| Need | Read |
|---|---|
| Routes, rules and optional parameters, API versions, controllers | https://chyabrung.com/docs/routing.md |
| Forms and rules | https://chyabrung.com/docs/validation.md |
| Returning errors, error pages | https://chyabrung.com/docs/error-handling.md |
| Layouts, components, forms in HTML | https://chyabrung.com/docs/views.md |
| Buttons and inputs that call Rust without JavaScript | https://chyabrung.com/docs/live.md |
| Charts, editors, npm packages in React | https://chyabrung.com/docs/react.md |
| Vue, a mobile app or a separate frontend | https://chyabrung.com/docs/frontend.md |
| Models, saving | https://chyabrung.com/docs/models.md |
| Relationships, loading without a query per row | https://chyabrung.com/docs/relationships.md |
| Enums and JSON columns, changing values before saving | https://chyabrung.com/docs/casts.md |
| Connections, transactions, raw SQL, search | https://chyabrung.com/docs/database.md |
| Every query method | https://chyabrung.com/docs/query-builder.md |
| Lists in pages | https://chyabrung.com/docs/pagination.md |
| Tables | https://chyabrung.com/docs/migrations.md |
| Rows to start with, fake data | https://chyabrung.com/docs/seeding.md, https://chyabrung.com/docs/factories.md |
| Login, password reset, sessions, roles, JWT, CSRF | https://chyabrung.com/docs/auth.md |
| Who may do what | https://chyabrung.com/docs/authorization.md |
| Codes from an authenticator app, passkeys | https://chyabrung.com/docs/two-factor.md, https://chyabrung.com/docs/passkeys.md |
| Tokens for apps and scripts | https://chyabrung.com/docs/api-tokens.md |
| CORS and other middleware | https://chyabrung.com/docs/middleware.md |
| JSON answers, OpenAPI | https://chyabrung.com/docs/resources.md, https://chyabrung.com/docs/openapi.md |
| Which fields JSON shows | https://chyabrung.com/docs/serialization.md |
| Calling other APIs | https://chyabrung.com/docs/http-client.md |
| Mail, notifications, uploads and files, images | https://chyabrung.com/docs/mail.md, https://chyabrung.com/docs/notifications.md, https://chyabrung.com/docs/storage.md, https://chyabrung.com/docs/images.md |
| Cache, Redis | https://chyabrung.com/docs/cache.md, https://chyabrung.com/docs/redis.md |
| WebSockets, server-sent events | https://chyabrung.com/docs/realtime.md |
| Money and numbers, dates, text | https://chyabrung.com/docs/numbers.md, https://chyabrung.com/docs/time.md, https://chyabrung.com/docs/strings.md |
| Several languages | https://chyabrung.com/docs/localization.md |
| Many customers in one app | https://chyabrung.com/docs/tenancy.md |
| Titles and previews for search engines | https://chyabrung.com/docs/seo.md |
| Work in the background, regular tasks | https://chyabrung.com/docs/jobs.md, https://chyabrung.com/docs/scheduling.md |
| Several things at once, locks | https://chyabrung.com/docs/concurrency.md |
| Limits on requests | https://chyabrung.com/docs/rate-limiting.md |
| A GraphQL API | https://chyabrung.com/docs/graphql.md |
| Several services that send each other messages | https://chyabrung.com/docs/services.md |
| Errors and retries between services | https://chyabrung.com/docs/services-errors.md |
| Redis, NATS, RabbitMQ, Kafka, MQTT or gRPC between services | https://chyabrung.com/docs/services-redis.md, https://chyabrung.com/docs/services-nats.md, https://chyabrung.com/docs/services-rabbitmq.md, https://chyabrung.com/docs/services-kafka.md, https://chyabrung.com/docs/services-mqtt.md, https://chyabrung.com/docs/services-grpc.md |
| Devices, sensors, MQTT: handlers, live pages | https://chyabrung.com/docs/mqtt.md, https://chyabrung.com/docs/mqtt-client.md |
| An MQTT broker in the app, accounts, clusters, bridges | https://chyabrung.com/docs/mqtt-broker.md, https://chyabrung.com/docs/mqtt-cluster.md |
| Orders or payments sent twice | https://chyabrung.com/docs/idempotency.md |
| Tests: which kind to use, requests, fakes | https://chyabrung.com/docs/testing.md, https://chyabrung.com/docs/testing-requests.md, https://chyabrung.com/docs/testing-fakes.md |
| Tests on PostgreSQL, in a browser, snapshots, load | https://chyabrung.com/docs/testing-database.md, https://chyabrung.com/docs/testing-browser.md, https://chyabrung.com/docs/testing-snapshots.md, https://chyabrung.com/docs/testing-load.md |
| How an app is built up, and what happens in a request | https://chyabrung.com/docs/architecture.md, https://chyabrung.com/docs/architecture-lifecycle.md |
| Modules, services, repositories and other patterns | https://chyabrung.com/docs/architecture-choosing.md, https://chyabrung.com/docs/architecture-modules.md, https://chyabrung.com/docs/architecture-patterns.md |
| A picture of the tables or the routes | https://chyabrung.com/docs/diagrams.md |
| Plugins: using, changing and making them | https://chyabrung.com/docs/plugins.md |
| Upload size, proxies, `.env` | https://chyabrung.com/docs/configuration.md |
| Coming from another framework | https://chyabrung.com/docs/coming-from-laravel.md, https://chyabrung.com/docs/coming-from-nestjs.md, https://chyabrung.com/docs/coming-from-spring-boot.md, https://chyabrung.com/docs/coming-from-aspnet.md, https://chyabrung.com/docs/coming-from-django.md, https://chyabrung.com/docs/coming-from-fastapi.md |
| Going live | https://chyabrung.com/docs/deployment.md |
| Moving an app to a newer version | https://chyabrung.com/docs/upgrading.md |
| Which versions get fixes, reporting a security problem, what comes next | https://chyabrung.com/docs/support.md, https://chyabrung.com/docs/roadmap.md |

## Rules

- Prefer views and live pages. Write JavaScript only when the user asks for it.
- `{{ value }}` is escaped. Use `|safe` only for HTML you made yourself.
- New routes are open to everyone. Add `.middleware(require_auth())` or a policy
  where a login is needed, and check in every action who may do it, not only in `mount`.
- `cors()` alone lets every website call the app. Name the frontend's address with
  `.allow_origin("https://...")`, and do not turn off CSRF protection to fix a `419`.
- A new app has a `User` model and the tables `users` and `sessions`. Do not make them again.
- For a login, run `chy make:auth` first. It has no pages; build those if the user wants them.
  Users confirm their email before the first login, and no answer tells who has an account: keep it so.
- Keep logins in the database with `database_sessions(key)`; `sessions(key)` cannot end a stolen one.
- Mobile apps log in with `tokens: Tokens` (`tokens.login`, `tokens.refresh`), not with a long-lived `jwt.issue`.
  `session.devices()` and `session.logout_device(&id)` list and end logins. `session.logout_others()` ends
  all others, `session.logout_user(id)` all of a user, and `session.remember(true)` before `login` keeps one for 30 days.
- Links in emails: `key.token(...)` makes a token that expires, and `absolute_url("/path")?` the full address. Set `APP_URL`.
- A request may be 2 MB. Raise it with `App::new().body_limit(...)` for uploads. Behind a proxy, set `TRUST_PROXY`.
- Keep passwords and keys in `.env`. Never print them or commit them.
- Change tables with a new migration, never by editing one that has run. In `schema.alter`,
  `table.rename_column("old", "new")` renames and `.change()` at the end of a column changes it (its foreign key stays).
  `table.drop_index(&["title"])`, `table.drop_unique(&["slug"])` and `table.drop_foreign("user_id")` take away what a column got.
- Show lists with `.paginate(page, 20)`, never `.limit(..)` with it. Without a model (`db.table(..)`), end the
  order with the key: `.order_by_desc("created_at").order_by_desc("id")`.
- Give a many-to-many table `table.primary(&["user_id", "role_id"])`, so a link is never made twice.
- Do not deploy, or drop tables with `chy db:fresh`, unless the user asks.

- In an app with tenants, a table of a tenant has a `tenant_id` and its model a field for it: the model
  then keeps to the tenant by itself. Never read `tenant_id` from the input.
- Set tenancy up with `chy add tenancy --by column` (one database) or `--by database` (one for each
  tenant): ask the user which. Add tenants with `chy tenant:create acme --name "Acme Inc."`. With
  `--by column`, tests need a tenant: `TestClient::new(app).host("acme.localhost")`.

## Before you say it is done

```sh
chy check    # mistakes in views, with file and line
chy test
```

In tests, `notification::fake()` and the other fakes catch what would be sent.

Fix what they report, then open the page in `chy dev` and look at it.
