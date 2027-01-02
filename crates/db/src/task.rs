//! Background tasks that keep the request's context: the app, its
//! database and cache, and the test clock.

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
    chyabrung_core::task::spawn(fut)
}
