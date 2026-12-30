//! The built-in health check: `GET /_chy/health`.
//!
//! Every app answers it. It says whether the app can serve requests: `200`
//! with `{"status":"ok"}`, or `503` with the names of the failing checks.
//! `chy deploy` waits for it before it sends visitors to a new version, and
//! Docker and load balancers can poll it.
//!
//! The database from `Db::connect_env()` is checked by itself. Add your own
//! checks with [`App::health_check`](crate::App::health_check):
//!
//! ```no_run
//! # use chyabrung_core::prelude::*;
//! async fn payments() -> Result<()> { Ok(()) }
//!
//! App::new().health_check("payments", payments);
//! ```
//!
//! It is answered before middleware and maintenance mode, so a login, a rate
//! limit or `chy down` never makes a running app look broken. Failure details
//! go to the log, not to the response.

use crate::error::Result;
use crate::response::{IntoResponse, Json, Response};
use futures_util::future::{join_all, BoxFuture};
use http::{header, HeaderValue, StatusCode};
use std::future::Future;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

/// Where the health check is served.
pub const HEALTH_PATH: &str = "/_chy/health";

/// A check that takes longer than this has failed.
const TIMEOUT: Duration = Duration::from_secs(3);
/// Results are reused this long, so polling cannot flood the database.
const REUSE: Duration = Duration::from_secs(1);

type CheckFn = Arc<dyn Fn() -> BoxFuture<'static, Result<()>> + Send + Sync>;

/// A named check.
#[derive(Clone)]
pub(crate) struct Check {
    name: String,
    run: CheckFn,
}

impl Check {
    pub(crate) fn new<F, Fut>(name: impl Into<String>, f: F) -> Self
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        Self { name: name.into(), run: Arc::new(move || Box::pin(f())) }
    }
}

static SHARED: RwLock<Vec<Check>> = RwLock::new(Vec::new());

/// Add a check to every app in this process, replacing one with the same
/// name. For framework parts such as the database; apps use
/// [`App::health_check`](crate::App::health_check).
pub fn register<F, Fut>(name: &str, f: F)
where
    F: Fn() -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<()>> + Send + 'static,
{
    let mut all = SHARED.write().unwrap_or_else(|e| e.into_inner());
    all.retain(|c| c.name != name);
    all.push(Check::new(name, f));
}

type Results = Vec<(String, bool)>;

/// The checks of one app.
#[derive(Default)]
pub(crate) struct Health {
    checks: Vec<Check>,
    last: tokio::sync::Mutex<Option<(Instant, Results)>>,
}

impl Health {
    pub(crate) fn new(checks: Vec<Check>) -> Self {
        Self { checks, last: Default::default() }
    }

    async fn results(&self) -> Results {
        // Held while checking: requests arriving meanwhile share the result.
        let mut last = self.last.lock().await;
        if let Some((at, results)) = last.as_ref() {
            if at.elapsed() < REUSE {
                return results.clone();
            }
        }
        let mut checks = SHARED.read().unwrap_or_else(|e| e.into_inner()).clone();
        checks.retain(|c| !self.checks.iter().any(|own| own.name == c.name));
        checks.extend(self.checks.iter().cloned());
        let results = join_all(checks.into_iter().map(|c| async move {
            let ok = match tokio::time::timeout(TIMEOUT, (c.run)()).await {
                Ok(Ok(())) => true,
                Ok(Err(e)) => {
                    tracing::warn!(check = %c.name, "health check failed: {}", e.message());
                    false
                }
                Err(_) => {
                    tracing::warn!(check = %c.name, "health check gave no answer within {}s", TIMEOUT.as_secs());
                    false
                }
            };
            (c.name, ok)
        }))
        .await;
        *last = Some((Instant::now(), results.clone()));
        results
    }

    pub(crate) async fn respond(&self) -> Response {
        let results = self.results().await;
        let healthy = results.iter().all(|(_, ok)| *ok);
        let word = |ok: bool| if ok { "ok" } else { "failing" };
        let checks: serde_json::Map<String, serde_json::Value> =
            results.into_iter().map(|(name, ok)| (name, word(ok).into())).collect();
        let mut body = serde_json::json!({ "status": word(healthy), "checks": checks });
        // Set by `chy deploy`, to tell the new version from the old one.
        if let Some(release) = crate::config::env_value("APP_RELEASE") {
            body["release"] = release.into();
        }
        let status = if healthy { StatusCode::OK } else { StatusCode::SERVICE_UNAVAILABLE };
        let mut res = (status, Json(body)).into_response();
        res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        res
    }
}
