# Multi-tenancy

Enable the `tenancy` feature. Tenants are resolved from subdomains:
`acme.example.com` → tenant `acme`.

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
- `acme.localhost:2007` works outside production (it is ignored when `APP_ENV=production`).
- `.header("x-tenant")` also accepts the slug from a header (APIs, tests).
- `.trust_forwarded_host(true)` reads `X-Forwarded-Host` behind a proxy.
- `www`, `app` and `api` are reserved by default (`.reserved(&[...])`).
- Resolvers: `StaticResolver` (fixed list), `DbResolver`, or implement `TenantResolver`.

## Per-tenant data

**Shared database, `tenant_id` column** (default):

```rust
async fn projects(db: TenantDb) -> Result<Json<Vec<Project>>> {
    Ok(Json(db.table("projects").get().await?))          // WHERE tenant_id = <current tenant>
}

async fn create(db: TenantDb, input: NewProject) -> Result<StatusCode> {
    db.insert("projects", &input).await?;                 // sets tenant_id
    Ok(StatusCode::CREATED)
}
```

The tenant always holds: `or_where` can't reach another tenant's rows, and
inserts through `db.table(..)` get the `tenant_id` too. `upsert` needs
`tenant_id` among its unique columns.

**Database per tenant:**

```rust
App::new().state(TenantDatabases::new("sqlite://data/{tenant}.db"))   // or Tenant::database_url
```

`TenantDb` then connects to (and caches) the tenant's own pool, with no
column filter. `db.unscoped()` gives you the raw handle. The connections of a tenant
without visitors close after 15 minutes. A changed `database_url` counts from the next
request on.

## Sessions and tenants

Put the tenant on the identity at login (`Identity::with_tenant(slug)`) and
add `tenant_guard()` **after** your session (or JWT) middleware. It returns
`403` when a signed-in identity belongs to another tenant, so a session
cookie from one workspace is useless on another:

```rust
App::new()
    .middleware(tenancy("example.com", DbResolver::new(db.clone())))
    .middleware(sessions(key))
    .middleware(tenant_guard())
```

For production, point a wildcard DNS record (`*.example.com`) at your server
and issue a wildcard certificate (DNS challenge), or terminate TLS at a CDN.
