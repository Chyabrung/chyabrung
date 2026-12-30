//! Subdomain-based multi-tenancy.
//!
//! `acme.example.com` → tenant `acme`. The [`tenancy`] middleware resolves the
//! tenant, rejects unknown ones with `404`, and makes it available through the
//! [`Tenant`] extractor. With the `db` feature, [`TenantDb`] scopes queries to
//! the tenant — either by a `tenant_id` column (shared database) or by
//! connecting to a per-tenant database ([`TenantDatabases`]).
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
use chyabrung_core::{Error, FromRequestParts, IntoResponse, Request, RequestExt, Response, Result};
use futures_util::future::BoxFuture;
use http::request::Parts;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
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
    /// Resolve a slug.
    async fn resolve(&self, slug: &str) -> Result<Option<Tenant>>;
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
        self.map.insert(t.slug.clone(), t);
        self
    }
}

#[async_trait::async_trait]
impl TenantResolver for StaticResolver {
    async fn resolve(&self, slug: &str) -> Result<Option<Tenant>> {
        Ok(self.map.get(slug).cloned())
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
}

#[cfg(feature = "db")]
#[async_trait::async_trait]
impl TenantResolver for DbResolver {
    async fn resolve(&self, slug: &str) -> Result<Option<Tenant>> {
        let row: Option<serde_json::Value> = self.db.table(&self.table).where_("slug", slug).first().await?;
        Ok(row.map(|mut r| Tenant {
            id: match &r["id"] {
                serde_json::Value::String(s) => s.clone(),
                other => other.to_string(),
            },
            slug: r["slug"].as_str().unwrap_or(slug).to_string(),
            name: r["name"].as_str().unwrap_or(slug).to_string(),
            database_url: r.as_object_mut().and_then(|o| o.remove("database_url")).and_then(|v| v.as_str().map(str::to_owned)),
            data: r,
        }))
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

    /// Extract the tenant slug from a host name.
    pub fn slug_from_host(&self, host: &str) -> Option<String> {
        let host = host.split(':').next().unwrap_or("").trim_end_matches('.').to_ascii_lowercase();
        for base in &self.base_domains {
            if let Some(sub) = host.strip_suffix(&format!(".{base}")) {
                let slug = sub.rsplit('.').next().unwrap_or(sub);
                if !slug.is_empty() && !self.reserved.iter().any(|r| r == slug) {
                    return Some(slug.to_string());
                }
            }
        }
        None
    }
}

impl Middleware for Tenancy {
    fn handle(&self, mut req: Request, next: Next) -> BoxFuture<'static, Response> {
        let this = self.clone();
        Box::pin(async move {
            let host = if this.trust_forwarded { req.header("x-forwarded-host") } else { None }
                .or_else(|| req.header("host"))
                .or_else(|| req.uri().host())
                .unwrap_or("")
                .to_string();
            let slug = this
                .slug_from_host(&host)
                .or_else(|| this.header.as_ref().and_then(|h| req.header(h)).map(str::to_owned));
            match slug {
                Some(slug) => match this.resolver.resolve(&slug).await {
                    Ok(Some(t)) => {
                        tracing::Span::current().record("tenant", t.slug.as_str());
                        req.extensions_mut().insert(t);
                    }
                    Ok(None) => return Error::not_found(format!("Unknown tenant `{slug}`")).into_response(),
                    Err(e) => return e.into_response(),
                },
                None if this.required => {
                    return Error::not_found("This page must be accessed on a tenant subdomain").into_response()
                }
                None => {}
            }
            // Database per tenant: models without `&db` (`Post::find(id)`)
            // must use the tenant's database for the rest of the request.
            #[cfg(feature = "db")]
            if let Some(t) = req.extensions().get::<Tenant>().cloned() {
                let dbs = chyabrung_core::extract::app_context(req.extensions())
                    .and_then(|c| c.state().get::<TenantDatabases>().cloned());
                if let Some(dbs) = dbs {
                    return match dbs.get(&t).await {
                        Ok(db) => db.scope(next(req)).await,
                        Err(e) => e.into_response(),
                    };
                }
            }
            next(req).await
        })
    }
}

/// Middleware that keeps sessions inside their tenant.
///
/// Requires a resolved [`Tenant`] (404 otherwise) and, when someone is
/// signed in, that their [`Identity`](chyabrung_auth::Identity) belongs to
/// that tenant (`Identity::with_tenant(tenant.slug)`), returning 403 if not.
/// Add it **after** `tenancy(..)` and your session or JWT middleware:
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
            let Some(tenant) = req.extensions().get::<Tenant>().cloned() else {
                return Error::not_found("Open this on your workspace subdomain").into_response();
            };
            if let Some(id) = req.extensions().get::<chyabrung_auth::Identity>() {
                if id.tenant.as_deref() != Some(tenant.slug.as_str()) {
                    return Error::forbidden("This session belongs to another workspace").into_response();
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
    use std::sync::Arc;
    use tokio::sync::Mutex;

    /// Database-per-tenant connections, created lazily and cached.
    ///
    /// The URL comes from `Tenant::database_url`, or the template with
    /// `{tenant}` replaced by the slug (e.g. `sqlite://data/{tenant}.db`).
    #[derive(Clone)]
    pub struct TenantDatabases {
        template: String,
        pool: Arc<Mutex<HashMap<String, Db>>>,
    }

    impl std::fmt::Debug for TenantDatabases {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("TenantDatabases").field("template", &self.template).finish()
        }
    }

    impl TenantDatabases {
        /// Create with a URL template.
        pub fn new(template: impl Into<String>) -> Self {
            Self { template: template.into(), pool: Arc::new(Mutex::new(HashMap::new())) }
        }
        /// The database for a tenant.
        pub async fn get(&self, t: &Tenant) -> Result<Db> {
            let mut pool = self.pool.lock().await;
            if let Some(db) = pool.get(&t.slug) {
                return Ok(db.clone());
            }
            let url = t.database_url.clone().unwrap_or_else(|| self.template.replace("{tenant}", &t.slug));
            let db = Db::connect(&url).await?;
            pool.insert(t.slug.clone(), db.clone());
            Ok(db)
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

    #[test]
    fn slugs() {
        let t = tenancy("example.com", StaticResolver::new());
        assert_eq!(t.slug_from_host("acme.example.com").as_deref(), Some("acme"));
        assert_eq!(t.slug_from_host("acme.example.com:8080").as_deref(), Some("acme"));
        assert_eq!(t.slug_from_host("acme.localhost:2007").as_deref(), Some("acme"));
        assert_eq!(t.slug_from_host("example.com"), None);
        assert_eq!(t.slug_from_host("www.example.com"), None);
        assert_eq!(t.slug_from_host("evil.com"), None);
        assert_eq!(t.slug_from_host("acme.example.com.evil.com"), None);
    }
}
