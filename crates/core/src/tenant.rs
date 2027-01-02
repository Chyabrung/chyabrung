//! The tenant the current code works for.
//!
//! The `tenancy` middleware and the worker of a queue set it. What an app
//! shares between its tenants asks for it, such as the cache and live updates.

use crate::error::{Error, Result};
use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// The tenant a request or job belongs to. A queue stores it with the job.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Current {
    /// The value in the `tenant_id` columns.
    pub id: String,
    /// The name in the address.
    pub slug: String,
    /// The address, `acme.example.com`, when it is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// Whether the tenant has a database of its own, without `tenant_id` columns.
    #[serde(default)]
    pub own_database: bool,
}

tokio::task_local! {
    static CURRENT: Option<Current>;
}

/// The tenant of the code running now.
pub fn current() -> Option<Current> {
    CURRENT.try_with(Clone::clone).ok().flatten()
}

/// Run `fut` for `tenant`, or for none.
pub async fn scope<F: Future>(tenant: Option<Current>, fut: F) -> F::Output {
    CURRENT.scope(tenant, fut).await
}

/// `name`, as a key no other tenant has.
pub fn key(name: &str) -> String {
    match current() {
        Some(tenant) => format!("tenant:{}:{name}", tenant.id),
        None => name.to_string(),
    }
}

/// Opens what belongs to a tenant, such as its database, around a job.
pub trait Enter: Send + Sync {
    /// Run `job` for `tenant`.
    fn enter<'a>(&'a self, tenant: &'a Current, job: BoxFuture<'static, Result<()>>) -> BoxFuture<'a, Result<()>>;
}

fn guard() -> Option<Arc<AtomicBool>> {
    crate::extract::request_local("chy:tenant-guard", Arc::<AtomicBool>::default)
}

/// From now on, this request is only for who belongs to its tenant.
pub fn protect() {
    if let Some(guard) = guard() {
        guard.store(true, Ordering::Relaxed);
    }
}

/// Whether [`protect`] was called for this request.
pub fn is_protected() -> bool {
    guard().is_some_and(|guard| guard.load(Ordering::Relaxed))
}

/// Refuse somebody who logged in to another tenant (`theirs`), when the
/// request is [protected](protect).
pub fn admit(theirs: Option<&str>) -> Result<()> {
    if !is_protected() || current().map(|t| t.slug).as_deref() == theirs {
        return Ok(());
    }
    Err(Error::forbidden("This session belongs to another workspace"))
}
