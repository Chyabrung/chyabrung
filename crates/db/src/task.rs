//! Background tasks that keep the request's context: the app, its
//! database and cache, and the test clock.

use crate::cache::{scoped_store, CacheStore};
use crate::db::{scoped_db, Db};
use std::future::Future;
use tokio::task::JoinHandle;

/// Start a background task that keeps the current context, so
/// `Post::find`, `Cache::get` and friends inside it use the same database
/// and cache as the code that started it.
///
/// ```no_run
/// # async fn run() {
/// chyabrung_db::task::spawn(async {
///     let _ = chyabrung_db::Cache::forget("stats").await;
/// });
/// # }
/// ```
pub fn spawn<F>(fut: F) -> JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    let context = chyabrung_core::task::Context::capture();
    let db = scoped_db();
    let cache = scoped_store();
    tokio::spawn(context.scope(with_db(db, with_cache(cache, fut))))
}

async fn with_db<F: Future>(db: Option<Db>, fut: F) -> F::Output {
    match db {
        Some(db) => db.scope(fut).await,
        None => fut.await,
    }
}

async fn with_cache<F: Future>(cache: Option<CacheStore>, fut: F) -> F::Output {
    match cache {
        Some(store) => store.scope(fut).await,
        None => fut.await,
    }
}
