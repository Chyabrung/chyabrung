//! Subdomain-based multi-tenancy.
//!
//! `acme.example.com` → tenant `acme`. The [`tenancy`] middleware resolves the
//! tenant, rejects unknown ones with `404`, and makes it available through the
//! [`Tenant`] extractor. With the `db` feature, [`TenantDb`] scopes queries to
//! the tenant — either by a `tenant_id` column (shared database) or by
//! connecting to a per-tenant database ([`TenantDatabases`]).
//!
//! Inside a request of a tenant, models whose table has a `tenant_id` only
//! find and change the rows of that tenant, and the cache, rate limits, live
//! updates and jobs are its own. [`without_tenant`] leaves the tenant for a
//! moment, and [`Tenants`] enters one outside a request.
//!
//! ```
//! # use chyabrung::prelude::*;
//! # use chyabrung::tenancy::*;
//! let resolver = StaticResolver::new()
//!     .tenant(Tenant::new("1", "acme", "Acme Inc."))
//!     .tenant(Tenant::new("2", "globex", "Globex"));
//! let app = App::bare()
//!     .middleware(tenancy("example.com", resolver))
//!     .routes(|route| {
//!         route.get("/", |t: Tenant| async move { format!("Welcome to {}", t.name) });
//!     });
//! ```

use chyabrung_core::middleware::{Middleware, Next};
use chyabrung_core::tenant::{self, Current, Enter};
use chyabrung_core::{Error, FromRequestParts, IntoResponse, Request, RequestExt, Response, Result};
use futures_util::future::BoxFuture;
use http::request::Parts;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;

use crate::futures_util;

/// A tenant.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Tenant {
    /// Tenant id (used for `tenant_id` scoping).
    pub id: String,
    /// Subdomain slug.
    pub slug: String,
    /// Display name.
    pub name: String,
    /// Optional dedicated database URL. It holds a password, so it is left out
    /// when a tenant is turned into JSON or printed.
    #[serde(default, skip_serializing)]
    pub database_url: Option<String>,
    /// Any extra settings.
    #[serde(default)]
    pub data: serde_json::Value,
}

impl std::fmt::Debug for Tenant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tenant")
            .field("id", &self.id)
            .field("slug", &self.slug)
            .field("name", &self.name)
            .field("has_database", &self.database_url.is_some())
            .field("data", &self.data)
            .finish()
    }
}

impl Tenant {
    /// A tenant with id, slug and name.
    pub fn new(id: impl Into<String>, slug: impl Into<String>, name: impl Into<String>) -> Self {
        Self { id: id.into(), slug: slug.into(), name: name.into(), database_url: None, data: serde_json::Value::Null }
    }
    /// Give the tenant its own database.
    pub fn with_database(mut self, url: impl Into<String>) -> Self {
        self.database_url = Some(url.into());
        self
    }
}

impl Tenant {
    fn current(&self, host: Option<String>, own_database: bool) -> Current {
        Current { id: self.id.clone(), slug: self.slug.clone(), host, own_database }
    }
}

impl FromRequestParts for Tenant {
    async fn from_request_parts(parts: &mut Parts) -> Result<Self> {
        parts
            .extensions
            .get::<Tenant>()
            .cloned()
            .ok_or_else(|| Error::not_found("No tenant for this host; visit <tenant>.<your-domain>"))
    }
}

/// Looks tenants up by slug.
#[async_trait::async_trait]
pub trait TenantResolver: Send + Sync {
    /// Resolve a slug. It comes in small letters.
    async fn resolve(&self, slug: &str) -> Result<Option<Tenant>>;
    /// Every tenant, for [`Tenants::each`] and [`Tenants::migrate`].
    async fn all(&self) -> Result<Vec<Tenant>> {
        Err(Error::internal("This `TenantResolver` can't list its tenants: give it an `all` function too"))
    }
}

/// A fixed set of tenants.
#[derive(Debug, Clone, Default)]
pub struct StaticResolver {
    map: HashMap<String, Tenant>,
}

impl StaticResolver {
    /// Empty.
    pub fn new() -> Self {
        Self::default()
    }
    /// Add a tenant.
    pub fn tenant(mut self, t: Tenant) -> Self {
        self.map.insert(t.slug.to_lowercase(), t);
        self
    }
}

#[async_trait::async_trait]
impl TenantResolver for StaticResolver {
    async fn resolve(&self, slug: &str) -> Result<Option<Tenant>> {
        Ok(self.map.get(slug).cloned())
    }
    async fn all(&self) -> Result<Vec<Tenant>> {
        let mut all: Vec<Tenant> = self.map.values().cloned().collect();
        all.sort_by(|a, b| a.slug.cmp(&b.slug));
        Ok(all)
    }
}

/// Resolves tenants from a `tenants` table (`id`, `slug`, `name`, optional `database_url`).
#[cfg(feature = "db")]
#[derive(Debug, Clone)]
pub struct DbResolver {
    db: chyabrung_db::Db,
    table: String,
}

#[cfg(feature = "db")]
impl DbResolver {
    /// Use the `tenants` table.
    pub fn new(db: chyabrung_db::Db) -> Self {
        Self { db, table: "tenants".into() }
    }
    /// Use another table.
    pub fn table(mut self, t: &str) -> Self {
        self.table = t.into();
        self
    }
    fn tenant(mut row: serde_json::Value) -> Tenant {
        let text = |v: &serde_json::Value| v.as_str().map(str::to_owned);
        let slug = text(&row["slug"]).unwrap_or_default();
        Tenant {
            id: text(&row["id"]).unwrap_or_else(|| row["id"].to_string()),
            name: text(&row["name"]).unwrap_or_else(|| slug.clone()),
            slug,
            database_url: row.as_object_mut().and_then(|o| o.remove("database_url")).and_then(|v| text(&v)),
            data: row,
        }
    }
}

#[cfg(feature = "db")]
#[async_trait::async_trait]
impl TenantResolver for DbResolver {
    async fn resolve(&self, slug: &str) -> Result<Option<Tenant>> {
        let mut row: Option<serde_json::Value> = self.db.table(&self.table).where_("slug", slug).first().await?;
        if row.is_none() {
            // Written with capitals in the table. Addresses are in small letters.
            let column = self.db.dialect().quote_ident("slug");
            row = self.db.table(&self.table).where_raw(&format!("lower({column}) = ?"), [slug.into()]).first().await?;
        }
        Ok(row.map(Self::tenant))
    }
    async fn all(&self) -> Result<Vec<Tenant>> {
        let rows: Vec<serde_json::Value> = self.db.table(&self.table).order_by("slug").get().await?;
        Ok(rows.into_iter().map(Self::tenant).collect())
    }
}

/// The tenancy middleware.
#[derive(Clone)]
pub struct Tenancy {
    base_domains: Vec<String>,
    resolver: Arc<dyn TenantResolver>,
    required: bool,
    header: Option<String>,
    trust_forwarded: bool,
    reserved: Vec<String>,
}

/// Resolve tenants from subdomains of `base_domain` (e.g. `example.com`).
/// `localhost` subdomains (`acme.localhost`) also work outside production.
///
/// Add [`tenant_guard`] after your session middleware so a user signed in to
/// one tenant cannot use that session on another tenant's subdomain.
pub fn tenancy(base_domain: &str, resolver: impl TenantResolver + 'static) -> Tenancy {
    Tenancy {
        base_domains: if !chyabrung_core::config::is_local() {
            vec![base_domain.to_ascii_lowercase()]
        } else {
            vec![base_domain.to_ascii_lowercase(), "localhost".into()]
        },
        resolver: Arc::new(resolver),
        required: true,
        header: None,
        trust_forwarded: false,
        reserved: vec!["www".into(), "app".into(), "api".into()],
    }
}

impl Tenancy {
    /// Allow requests without a tenant (e.g. the marketing site on the apex domain).
    pub fn optional(mut self) -> Self {
        self.required = false;
        self
    }
    /// Also accept the tenant slug from a header (e.g. `X-Tenant`, handy for APIs and tests).
    pub fn header(mut self, name: &str) -> Self {
        self.header = Some(name.to_ascii_lowercase());
        self
    }
    /// Use `X-Forwarded-Host` (behind a trusted proxy).
    pub fn trust_forwarded_host(mut self, on: bool) -> Self {
        self.trust_forwarded = on;
        self
    }
    /// Subdomains that are never tenants (default: www, app, api).
    pub fn reserved(mut self, names: &[&str]) -> Self {
        self.reserved = names.iter().map(|s| s.to_string()).collect();
        self
    }

    /// Extract the tenant slug from a host name. `x.acme.example.com` is not
    /// the address of `acme`.
    pub fn slug_from_host(&self, host: &str) -> Option<String> {
        self.split_host(host).map(|(slug, _)| slug)
    }

    /// The slug, and the domain it is under.
    fn split_host(&self, host: &str) -> Option<(String, &str)> {
        let host = host.split(':').next().unwrap_or("").trim_end_matches('.').to_ascii_lowercase();
        self.base_domains.iter().find_map(|base| {
            let slug = host.strip_suffix(base.as_str())?.strip_suffix('.')?;
            let known = !slug.is_empty() && !slug.contains('.') && !self.reserved.iter().any(|r| r == slug);
            known.then(|| (slug.to_string(), base.as_str()))
        })
    }

    fn host_of(&self, req: &Request) -> String {
        // With several proxies, each adds its own: the first is what the visitor asked for.
        let forwarded = if self.trust_forwarded { req.header("x-forwarded-host") } else { None };
        let host = forwarded.and_then(|h| h.split(',').next()).map(str::trim).filter(|h| !h.is_empty());
        host.or_else(|| req.header("host")).or_else(|| req.uri().host()).unwrap_or("").to_string()
    }
}

/// Whether tenancy let a request through that is for no tenant.
#[derive(Clone, Copy)]
struct NoTenant;

impl Middleware for Tenancy {
    fn handle(&self, mut req: Request, next: Next) -> BoxFuture<'static, Response> {
        let this = self.clone();
        Box::pin(async move {
            let found = this.split_host(&this.host_of(&req)).map(|(slug, base)| (slug, base.to_string()));
            let named = || {
                let slug = req.header(this.header.as_ref()?)?.trim().to_lowercase();
                (!slug.is_empty()).then(|| (slug, this.base_domains[0].clone()))
            };
            let Some((slug, base)) = found.or_else(named) else {
                if this.required {
                    return Error::not_found("This page must be accessed on a tenant subdomain").into_response();
                }
                req.extensions_mut().insert(NoTenant);
                return next(req).await;
            };
            let tenant = match this.resolver.resolve(&slug).await {
                Ok(Some(tenant)) => tenant,
                Ok(None) => return Error::not_found(format!("Unknown tenant `{slug}`")).into_response(),
                Err(e) => return e.into_response(),
            };
            tracing::Span::current().record("tenant", tenant.slug.as_str());
            req.extensions_mut().insert(tenant.clone());
            let host = Some(format!("{slug}.{base}"));
            // Database per tenant: models without `&db` (`Post::find(id)`)
            // must use the tenant's database for the rest of the request.
            #[cfg(feature = "db")]
            {
                let dbs = chyabrung_core::extract::app_context(req.extensions())
                    .and_then(|c| c.state().get::<TenantDatabases>().cloned());
                if let Some(dbs) = dbs {
                    return match dbs.get(&tenant).await {
                        Ok(db) => tenant::scope(Some(tenant.current(host, true)), db.scope(next(req))).await,
                        Err(e) => e.into_response(),
                    };
                }
            }
            tenant::scope(Some(tenant.current(host, false)), next(req)).await
        })
    }
}

/// Run `work` for no tenant in particular: models see the rows of every
/// tenant, and with a database per tenant they use the database of the app.
/// The cache, rate limits and live updates are those of the app too.
///
/// ```ignore
/// let all = without_tenant(async { Project::query().count().await }).await?;
/// ```
///
/// Use it for your own overviews, never for what a tenant sees.
pub async fn without_tenant<F: Future>(work: F) -> F::Output {
    // Boxed, like the work of `Tenants`: nested, such futures fill the stack.
    let work = Box::pin(work);
    #[cfg(feature = "db")]
    if tenant::current().is_some_and(|t| t.own_database) {
        return tenant::scope(None, chyabrung_db::Db::unscoped(work)).await;
    }
    tenant::scope(None, work).await
}

/// The tenants outside a request: in queue workers, the schedule, commands
/// and migrations.
///
/// ```ignore
/// let tenants = Tenants::new(DbResolver::new(db.clone())).databases(dbs.clone());
///
/// tenants.run("acme", async { Project::query().count().await }).await?;
/// tenants.each(|tenant| async move { send_report(&tenant).await }).await?;
/// ```
#[derive(Clone)]
pub struct Tenants {
    resolver: Arc<dyn TenantResolver>,
    #[cfg(feature = "db")]
    databases: Option<TenantDatabases>,
}

impl std::fmt::Debug for Tenants {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tenants").finish_non_exhaustive()
    }
}

impl Tenants {
    /// The tenants of this resolver, the same as for [`tenancy`].
    pub fn new(resolver: impl TenantResolver + 'static) -> Self {
        Self {
            resolver: Arc::new(resolver),
            #[cfg(feature = "db")]
            databases: None,
        }
    }

    /// Each tenant has its own database, the same as in `App::state`.
    #[cfg(feature = "db")]
    pub fn databases(mut self, databases: TenantDatabases) -> Self {
        self.databases = Some(databases);
        self
    }

    /// Every tenant, by slug.
    pub async fn all(&self) -> Result<Vec<Tenant>> {
        without_tenant(self.resolver.all()).await
    }

    /// Run `work` for the tenant with this slug, as in a request of it.
    pub async fn run<T>(&self, slug: &str, work: impl Future<Output = Result<T>>) -> Result<T> {
        self.within(slug, None, Box::pin(work)).await
    }

    async fn within<T>(&self, slug: &str, host: Option<String>, work: impl Future<Output = Result<T>>) -> Result<T> {
        let found = without_tenant(self.resolver.resolve(&slug.to_lowercase())).await?;
        let tenant = found.ok_or_else(|| Error::not_found(format!("Unknown tenant `{slug}`")))?;
        self.work(&tenant, host, work).await
    }

    async fn work<T>(&self, tenant: &Tenant, host: Option<String>, work: impl Future<Output = Result<T>>) -> Result<T> {
        #[cfg(feature = "db")]
        if let Some(dbs) = &self.databases {
            let db = dbs.get(tenant).await?;
            return tenant::scope(Some(tenant.current(host, true)), db.scope(work)).await;
        }
        tenant::scope(Some(tenant.current(host, false)), work).await
    }

    /// Run `work` for every tenant, one after the other. When it fails for
    /// one, the others still get their turn, and the error names those that failed.
    pub async fn each<F, Fut>(&self, work: F) -> Result<()>
    where
        F: Fn(Tenant) -> Fut,
        Fut: Future<Output = Result<()>>,
    {
        let mut failed = Vec::new();
        for tenant in self.all().await? {
            if let Err(e) = self.work(&tenant, None, Box::pin(work(tenant.clone()))).await {
                tracing::error!(tenant = %tenant.slug, "failed for this tenant: {}", e.message());
                failed.push(format!("{}: {}", tenant.slug, e.message()));
            }
        }
        match failed.is_empty() {
            true => Ok(()),
            false => Err(Error::internal(format!("It failed for these tenants: {}", failed.join("; ")))),
        }
    }

    /// Run the pending migrations in the database of every tenant. Call it in
    /// `src/main.rs`, after the migrations of the app's own database.
    ///
    /// When the app is started by `chy db:migrate --tenants`, `db:rollback
    /// --tenants` or `db:status --tenants`, this performs that command for
    /// every tenant instead, and exits. `chy tenant:create` starts it too, and
    /// then it also creates the database of the new tenant.
    #[cfg(feature = "db")]
    pub async fn migrate(&self, migrator: &chyabrung_db::Migrator) -> Result<()> {
        let Some(dbs) = &self.databases else {
            return Err(Error::internal("`tenants.migrate(..)` is for tenants with databases of their own: add `.databases(dbs)`"));
        };
        if let Some(command) = chyabrung_db::migrate::asked_command() {
            let one = chyabrung_core::config::env_value("CHY_TENANT");
            let done = match &one {
                Some(slug) => self.create(slug, dbs, migrator).await,
                None => {
                    self.each(|tenant| {
                        let command = command.clone();
                        async move {
                            println!("\n{}", tenant.slug);
                            let done = migrator.command(&chyabrung_db::Db::current()?, &command).await;
                            dbs.close(&tenant);
                            done
                        }
                    })
                    .await
                }
            };
            if let Err(e) = &done {
                eprintln!("\x1b[31merror:\x1b[0m {}", e.message());
            }
            std::process::exit(i32::from(done.is_err()));
        }
        if chyabrung_core::check::only_looking() {
            return Ok(());
        }
        // One at a time: open databases of many tenants are more than a server accepts.
        self.each(|tenant| async move {
            let done = migrator.run(&chyabrung_db::Db::current()?).await;
            dbs.close(&tenant);
            done.map(|_| ())
        })
        .await
    }

    /// The database of a new tenant, with its tables.
    #[cfg(feature = "db")]
    async fn create(&self, slug: &str, dbs: &TenantDatabases, migrator: &chyabrung_db::Migrator) -> Result<()> {
        let found = without_tenant(self.resolver.resolve(slug)).await?;
        let tenant = found.ok_or_else(|| Error::not_found(format!("Unknown tenant `{slug}`")))?;
        match chyabrung_db::Db::create_database(&dbs.url(&tenant)?).await? {
            true => println!("\x1b[32m✓\x1b[0m created the database of {slug}"),
            false => println!("  the database of {slug} was there already"),
        }
        self.work(&tenant, None, Box::pin(async { migrator.command(&chyabrung_db::Db::current()?, "run").await })).await
    }
}

/// Jobs run for the tenant that sent them: `Worker::new(queue).tenants(tenants)`.
impl Enter for Tenants {
    fn enter<'a>(&'a self, tenant: &'a Current, job: BoxFuture<'static, Result<()>>) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.within(&tenant.slug, tenant.host.clone(), job))
    }
}

/// Middleware that keeps sessions inside their tenant.
///
/// When someone is signed in, their [`Identity`](chyabrung_auth::Identity)
/// must belong to the tenant of the request, or the answer is a 403. With a
/// database per tenant, a login belongs to its tenant by itself; with a shared
/// one, add `.in_this_tenant()` where you make the identity of a user.
///
/// On the main site (with [`Tenancy::optional`]), only logins without a tenant
/// pass. Add it after `tenancy(..)`:
///
/// ```ignore
/// App::new()
///     .middleware(tenancy("example.com", resolver))
///     .middleware(sessions(key))
///     .middleware(tenant_guard())
/// ```
#[cfg(feature = "auth")]
pub fn tenant_guard() -> TenantGuard {
    TenantGuard
}

/// See [`tenant_guard`].
#[cfg(feature = "auth")]
#[derive(Debug, Clone, Copy)]
pub struct TenantGuard;

#[cfg(feature = "auth")]
impl Middleware for TenantGuard {
    fn handle(&self, req: Request, next: Next) -> BoxFuture<'static, Response> {
        Box::pin(async move {
            let known = req.extensions().get::<Tenant>().is_some() || req.extensions().get::<NoTenant>().is_some();
            if !known {
                return Error::not_found("Open this on your workspace subdomain").into_response();
            }
            // Also for who is recognized later, by middleware of a route.
            tenant::protect();
            if let Some(id) = req.extensions().get::<chyabrung_auth::Identity>() {
                if let Err(e) = tenant::admit(id.tenant.as_deref()) {
                    return e.into_response();
                }
            }
            next(req).await
        })
    }
}

#[cfg(feature = "db")]
pub use scoped::{TenantDatabases, TenantDb};

#[cfg(feature = "db")]
mod scoped {
    use super::Tenant;
    use chyabrung_core::extract::state_from_parts;
    use chyabrung_core::{Error, FromRequestParts, Result};
    use chyabrung_db::{Db, QueryBuilder};
    use http::request::Parts;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    use tokio::sync::OnceCell;

    /// How long the connections of a tenant without visitors stay open.
    const KEEP: Duration = Duration::from_secs(15 * 60);

    /// Database-per-tenant connections, created lazily and cached.
    ///
    /// The URL comes from `Tenant::database_url`, or the template with
    /// `{tenant}` replaced by the slug (e.g. `sqlite://data/{tenant}.db`).
    /// When it changes, the next request connects to the new database. The
    /// connections of a tenant nobody visits are closed after 15 minutes.
    #[derive(Clone)]
    pub struct TenantDatabases {
        /// Or why there is none.
        template: std::result::Result<String, String>,
        open: Arc<Mutex<HashMap<String, Open>>>,
        pub(super) keep: Duration,
    }

    /// The database of one tenant. Requests that still use it when it is
    /// removed here keep it open until they are done.
    struct Open {
        url: String,
        db: Arc<OnceCell<Db>>,
        used: Instant,
    }

    impl std::fmt::Debug for TenantDatabases {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("TenantDatabases").finish_non_exhaustive()
        }
    }

    impl TenantDatabases {
        /// Create with a URL template.
        pub fn new(template: impl Into<String>) -> Self {
            Self { template: Ok(template.into()), open: Arc::default(), keep: KEEP }
        }
        /// Next to the database of the app, with the settings in `.env`: for an
        /// app with the database `shop`, the tenant `acme` has `shop_acme`. For
        /// `database/database.sqlite` it is `database/tenants/acme.sqlite`.
        pub fn from_env() -> Self {
            let template = chyabrung_core::config::database_url().and_then(|url| beside(&url));
            Self { template, open: Arc::default(), keep: KEEP }
        }
        pub(super) fn url(&self, t: &Tenant) -> Result<String> {
            if let Some(url) = &t.database_url {
                return Ok(url.clone());
            }
            let template = self.template.as_ref().map_err(|why| Error::internal(why.clone()))?;
            Ok(template.replace("{tenant}", &t.slug))
        }
        /// Forget the connections of a tenant. The next use connects again.
        pub(super) fn close(&self, t: &Tenant) {
            let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
            open.retain(|slug, o| *slug != t.slug || o.url.contains(":memory:"));
        }
        /// The database for a tenant.
        pub async fn get(&self, t: &Tenant) -> Result<Db> {
            let url = self.url(t)?;
            // Not locked while connecting: a tenant whose database is down
            // must not hold up the others.
            let db = self.opened(&t.slug, &url);
            db.get_or_try_init(|| Db::connect(&url)).await.cloned()
        }
        fn opened(&self, slug: &str, url: &str) -> Arc<OnceCell<Db>> {
            let now = Instant::now();
            let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
            // A database in memory is gone once it is closed.
            open.retain(|s, o| s == slug || now.duration_since(o.used) < self.keep || o.url.contains(":memory:"));
            let new = || Open { url: url.to_string(), db: Arc::default(), used: now };
            let mine = open.entry(slug.to_string()).or_insert_with(new);
            if mine.url != url {
                *mine = new();
            }
            mine.used = now;
            mine.db.clone()
        }
        #[cfg(test)]
        pub(super) fn count(&self) -> usize {
            self.open.lock().unwrap().len()
        }
    }

    /// The URL for the databases of tenants, from that of the app.
    pub(super) fn beside(url: &str) -> std::result::Result<String, String> {
        if url.contains(":memory:") {
            return Ok(url.to_string());
        }
        let (address, query) = url.split_at(url.find('?').unwrap_or(url.len()));
        if chyabrung_db::Dialect::from_url(url) == Some(chyabrung_db::Dialect::Sqlite) {
            let name = address.rfind(['/', ':']).map_or(0, |i| i + 1);
            let extension = address[name..].rfind('.').map_or("", |i| &address[name + i..]);
            return Ok(format!("{}tenants/{{tenant}}{extension}{query}", &address[..name]));
        }
        let host = address.find("://").map_or(0, |i| i + 3);
        match address[host..].split_once('/') {
            Some((_, name)) if !name.is_empty() => Ok(format!("{address}_{{tenant}}{query}")),
            _ => Err("The database URL names no database, and those of tenants are named after it".into()),
        }
    }

    /// A tenant-scoped database handle.
    ///
    /// - With [`TenantDatabases`] registered as state: the tenant's own database.
    /// - Otherwise: the shared `State<Db>`, with every `table()` query filtered
    ///   by `tenant_id` and `insert()` setting it.
    #[derive(Debug, Clone)]
    pub struct TenantDb {
        db: Db,
        tenant: Tenant,
        column: Option<&'static str>,
    }

    impl TenantDb {
        /// Build a column-scoped handle.
        pub fn scoped(db: Db, tenant: Tenant) -> Self {
            Self { db, tenant, column: Some("tenant_id") }
        }
        /// The tenant.
        pub fn tenant(&self) -> &Tenant {
            &self.tenant
        }
        /// The raw (unscoped) database.
        pub fn unscoped(&self) -> &Db {
            &self.db
        }
        /// A query on `table`, kept to this tenant: it never sees or changes
        /// another tenant's rows (also with `or_where`), and inserted rows get
        /// the `tenant_id`.
        pub fn table(&self, table: &str) -> QueryBuilder {
            let q = self.db.table(table);
            match self.column {
                Some(c) => q.scoped_to(c, self.tenant.id.clone()),
                None => q,
            }
        }
        /// Insert a row, setting `tenant_id`. Returns the new id.
        pub async fn insert(&self, table: &str, data: &impl serde::Serialize) -> Result<i64> {
            self.table(table).insert_get_id(data).await
        }
    }

    impl FromRequestParts for TenantDb {
        async fn from_request_parts(parts: &mut Parts) -> Result<Self> {
            let tenant = Tenant::from_request_parts(parts).await?;
            if let Ok(dbs) = state_from_parts::<TenantDatabases>(parts) {
                let db = dbs.get(&tenant).await?;
                return Ok(TenantDb { db, tenant, column: None });
            }
            let db = state_from_parts::<Db>(parts).map_err(|_| {
                Error::internal("TenantDb needs `App::state(db)` or `App::state(TenantDatabases::new(..))`")
            })?;
            Ok(TenantDb::scoped(db, tenant))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_database_password_stays_private() {
        let url = "postgres://shop:s3cret@db/shop";
        let t: Tenant = serde_json::from_value(serde_json::json!({ "id": "1", "slug": "a", "name": "A", "database_url": url })).unwrap();
        assert_eq!(t.database_url.as_deref(), Some(url));
        assert!(!format!("{t:?}").contains("s3cret"));
        assert!(!serde_json::to_string(&t).unwrap().contains("s3cret"));
    }

    #[cfg(feature = "db")]
    #[test]
    fn databases_beside_the_one_of_the_app() {
        let beside = |url| scoped::beside(url).unwrap();
        assert_eq!(beside("postgres://u:p%40@db:5432/shop?sslmode=require"), "postgres://u:p%40@db:5432/shop_{tenant}?sslmode=require");
        assert_eq!(beside("mysql://root@localhost/shop"), "mysql://root@localhost/shop_{tenant}");
        assert_eq!(beside("sqlite://database/database.sqlite"), "sqlite://database/tenants/{tenant}.sqlite");
        assert_eq!(beside("sqlite://C:/my.apps/data?mode=rwc"), "sqlite://C:/my.apps/tenants/{tenant}?mode=rwc");
        assert_eq!(beside("sqlite:app.db"), "sqlite:tenants/{tenant}.db");
        assert_eq!(beside("sqlite::memory:"), "sqlite::memory:");
        assert!(scoped::beside("postgres://localhost").is_err() && scoped::beside("postgres://localhost/").is_err());
    }

    #[cfg(all(feature = "db", feature = "sqlite"))]
    #[tokio::test]
    async fn tenant_databases_follow_a_new_url_and_close_when_unused() {
        let dir = tempfile::tempdir().unwrap();
        let tenant = |slug: &str, file: &str| -> Tenant {
            let url = format!("sqlite://{}/{file}.db", dir.path().display().to_string().replace('\\', "/"));
            serde_json::from_value(serde_json::json!({ "id": slug, "slug": slug, "name": slug, "database_url": url })).unwrap()
        };
        let mut dbs = TenantDatabases::new("");
        let first = dbs.get(&tenant("a", "one")).await.unwrap();
        first.execute_script("CREATE TABLE here (id INTEGER)").await.unwrap();
        assert_eq!(dbs.get(&tenant("a", "one")).await.unwrap().table("here").count().await.unwrap(), 0);
        assert!(dbs.get(&tenant("a", "two")).await.unwrap().table("here").count().await.is_err(), "still the old database");
        assert_eq!(first.table("here").count().await.unwrap(), 0, "closed while in use");

        dbs.get(&tenant("b", "three")).await.unwrap();
        assert_eq!(dbs.count(), 2);
        dbs.keep = std::time::Duration::ZERO;
        dbs.get(&tenant("b", "three")).await.unwrap();
        assert_eq!(dbs.count(), 1);
    }

    #[cfg(all(feature = "db", feature = "sqlite", feature = "postgres"))]
    #[tokio::test]
    async fn one_unreachable_tenant_database_does_not_block_the_others() {
        let tenant = |slug: &str, url: String| -> Tenant {
            serde_json::from_value(serde_json::json!({ "id": slug, "slug": slug, "name": slug, "database_url": url })).unwrap()
        };
        // Accepts connections and never answers.
        let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let down = tenant("down", format!("postgres://a:b@{}/x", silent.local_addr().unwrap()));
        let dbs = TenantDatabases::new("");
        let other = dbs.clone();
        let waiting = tokio::spawn(async move { other.get(&down).await.is_ok() });
        let _held = silent.accept().await.unwrap();
        let up = tenant("up", "sqlite::memory:".into());
        tokio::time::timeout(std::time::Duration::from_secs(3), dbs.get(&up)).await.expect("blocked by the other tenant").unwrap();
        assert!(!waiting.is_finished());
        waiting.abort();
    }

    #[test]
    fn slugs() {
        let t = tenancy("example.com", StaticResolver::new());
        assert_eq!(t.slug_from_host("acme.example.com").as_deref(), Some("acme"));
        assert_eq!(t.slug_from_host("acme.example.com:8080").as_deref(), Some("acme"));
        assert_eq!(t.slug_from_host("acme.localhost:2007").as_deref(), Some("acme"));
        assert_eq!(t.slug_from_host("example.com"), None);
        assert_eq!(t.slug_from_host("www.example.com"), None);
        assert_eq!(t.slug_from_host("x.acme.example.com"), None);
        assert_eq!(t.slug_from_host("notexample.com"), None);
        assert_eq!(t.slug_from_host("evil.com"), None);
        assert_eq!(t.slug_from_host("acme.example.com.evil.com"), None);
    }
}
