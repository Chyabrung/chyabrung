# Multi-tenancy

Many customers in one app, each on their own subdomain: `acme.example.com` is the tenant `acme`.

## Set it up

```sh
chy add tenancy
```

It asks where the data of your tenants should live, and sets the app up for your answer:

| | One database, with a `tenant_id` column | A database for each tenant |
|---|---|---|
| Good for | most apps | strict separation, a backup for each customer |
| Without asking | `chy add tenancy --by column` | `chy add tenancy --by database` |
| The address without a tenant | answers `404` | is your main site, with the database of the app |

Then add your first tenant:

```sh
chy tenant:create acme --name "Acme Inc."
#  ✓ added acme to the `tenants` table
#  open http://acme.localhost:2007
```

With a database for each tenant, this also creates the database and its tables. When something
goes wrong there, fix it and run the same command again.

You can run `chy make:auth` before or after this. With a `tenant_id` column, `chy make:resource`,
`make:module`, `make:model` and `make:migration` add it to what they make from now on. Take it out of
tables that all tenants share, such as a list of countries.

`APP_DOMAIN` in `.env` is the domain the tenants are under: `localhost` on your computer, and
`example.com` on your server.

Changing your mind later means moving the data yourself, so choose with care.

## How it works

The command writes this for you. By hand it is:

```rust
use chyabrung::tenancy::*;

App::new()
    .state(db.clone())
    .middleware(tenancy("example.com", DbResolver::new(db.clone())))   // `tenants` table: id, slug, name[, database_url]
    .routes(|route| {
        route.get("/", |t: Tenant| async move { format!("Welcome to {}", t.name) });
    })
```

- Unknown tenants → `404`. Requests without a subdomain → `404`, unless you
  call `.optional()` (e.g. for a marketing site and signup on the apex domain).
- Capitals do not matter, and `x.acme.example.com` is not the address of `acme`.
- `acme.localhost:2007` works outside production (it is ignored when `APP_ENV=production`).
- `.header("x-tenant")` also accepts the slug from a header (APIs, tests).
- `.trust_forwarded_host(true)` reads `X-Forwarded-Host` behind a proxy. Only turn it on when
  the proxy sets that header itself.
- `www`, `app` and `api` are reserved by default (`.reserved(&[...])`).
- Resolvers: `StaticResolver` (fixed list), `DbResolver`, or implement `TenantResolver`.

## Per-tenant data

### One database for all tenants

Give every table that belongs to tenants a `tenant_id`, and the model a field for it:

```rust
#[model]
pub struct Project {
    pub id: i64,
    pub tenant_id: i64,
    pub title: String,
}
```

That is all. In a request of a tenant, the model only finds, changes and deletes the rows of
that tenant, and new rows get its `tenant_id`, whatever the visitor sends:

```rust
Project::query().latest().get().await?;              // the projects of this tenant
Project::create(&json!({ "title": "Website" })).await?;   // with the right tenant_id

route.get("/projects/{project}", |project: Project| async move { Json(project) });   // 404 for another tenant's
```

Relations, `unique(..)` and `exists(..)` in [validation](validation.md) keep to the tenant too.

> A model **without** a `tenant_id` field shows the rows of every tenant. Right for a list of
> countries, wrong for invoices. The same goes for `db.table("projects")` on `db: Db` and for SQL you
> write yourself. For tables without a model, use `TenantDb`.

Keep `tenant_id` out of your input types: visitors do not choose it.
A column that must be unique in each tenant needs an index on both columns:
`table.unique_on(&["tenant_id", "email"])`.

`TenantDb` does the same for a table by its name:

```rust
async fn projects(db: TenantDb) -> Result<Json<Vec<Project>>> {
    Ok(Json(db.table("projects").get().await?))          // WHERE tenant_id = <current tenant>
}

async fn create(db: TenantDb, input: NewProject) -> Result<StatusCode> {
    db.insert("projects", &input).await?;                 // sets tenant_id
    Ok(StatusCode::CREATED)
}
```

The tenant always holds: `or_where` can't reach another tenant's rows. `upsert` needs
`tenant_id` among its unique columns. In a `join`, only the first table is kept to the tenant:
add the `tenant_id` of the other one to the conditions.

### A database for each tenant

```rust
App::new()
    .state(db.clone())
    .state(TenantDatabases::new("postgres://app:secret@localhost/shop_{tenant}"))   // or the column `database_url`
```

Models and `TenantDb` then use the tenant's own database, without a `tenant_id`.
`db: Db` in a handler stays the database of the app, for what the tenants share.

The connections of a tenant without visitors close after 15 minutes. A changed `database_url`
counts from the next request on.

`TenantDatabases::from_env()` puts them next to the database of the app: with `DB_DATABASE=shop`,
the tenant `acme` has `shop_acme`. With SQLite it is `database/tenants/acme.sqlite`.

`chy tenant:create` creates the database. That needs a database user who may do so. Otherwise
create it yourself first. Your migrations run in all of them:

```rust
// src/main.rs, after the migrations of the app's own database
let dbs = TenantDatabases::from_env();
let tenants = Tenants::new(DbResolver::new(db.clone())).databases(dbs.clone());
if let Err(e) = tenants.migrate(&migrator).await {
    eprintln!("{e}");
    std::process::exit(1);
}
```

The app then migrates all of them when it starts, and these commands work:

```sh
chy db:migrate --tenants
chy db:status --tenants
chy db:rollback --tenants
```

When it fails for one tenant, the others are still migrated, and the error names the one that failed.

## What else is separate

In a request of a tenant, these are its own without any work from you:

- the [cache](cache.md) and its locks. `flush` still empties the whole store;
- [rate limits](rate-limiting.md);
- [live updates](interactive.md#live-updates): `live::refresh("orders")` reaches the browsers of this tenant;
- links from `absolute_url`, such as those in emails: `https://acme.example.com/..`;
- background tasks, event streams and WebSockets that the request starts.

Uploaded files are not: put the slug in the path, like `format!("{}/logos", tenant.slug)`.

## Jobs

A [job](jobs.md) runs for the tenant that sent it. With a database for each tenant, show the worker
where they are:

```rust
Worker::new(queue.clone()).register::<SendInvoice>().tenants(tenants.clone())
```

In the job, use models without `&db`. `ctx.state::<Db>()` is the database you gave the worker.

## Every tenant, or none

Outside a request, such as in a [schedule](scheduling.md) or a command, `Tenants` enters a tenant:

```rust
let tenants = Tenants::new(DbResolver::new(db.clone()));      // and `.databases(dbs)` if each has one

tenants.run("acme", async { Project::query().count().await }).await?;
tenants.each(|tenant| async move { send_report(&tenant).await }).await?;
```

For your own overview of all tenants, leave the tenant for a moment:

```rust
let total = without_tenant(async { Project::query().count().await }).await?;
```

## Logins

Add `tenant_guard()`. It answers `403` when a login belongs to another tenant, so the cookie or
token of one workspace is useless on another:

```rust
App::new()
    .middleware(tenancy("example.com", DbResolver::new(db.clone())))
    .middleware(database_sessions(key))
    .middleware(authenticate().jwt(jwt))
    .middleware(tenant_guard())
```

With a database for each tenant, that is all: its users are its own.

With one database, the `users` table needs a `tenant_id`, and the login has to say where the user
belongs. `chy add tenancy` does both. By hand, add the field and one call in `src/models/user.rs`:

```rust
pub fn identity(&self) -> Identity {
    Identity::new(self.id.to_string()).with_name(&self.name).in_this_tenant()
}
```

In the migration of `users`, replace `.unique()` on the email with
`table.unique_on(&["tenant_id", "email"])`, so that one person can have an account at two tenants.

With `.optional()`, the main site accepts visitors and logins without a tenant. A login of a tenant
gets a `403` there.

## Tests

Without a main site, a test visits a tenant too:

```rust
db.table("tenants").insert(&json!({ "slug": "acme", "name": "Acme" })).await?;
let c = TestClient::new(my_app::app(db, Key::generate())).host("acme.localhost");
```

## On your server

Set `APP_DOMAIN` to your domain.
For production, point a wildcard DNS record (`*.example.com`) at your server
and issue a wildcard certificate (DNS challenge), or terminate TLS at a CDN.
