//! Development diagnostics: the per-request SQL query log.
//!
//! In development, requests from browsers record every SQL statement they
//! run. If the request fails, the error page lists those queries and their
//! timings. Outside such a request, [`record_query`] does nothing.

use std::future::Future;
use std::sync::{Arc, Mutex};

/// A recorded query.
#[derive(Debug, Clone)]
pub struct QueryRecord {
    /// SQL text.
    pub sql: String,
    /// Duration in milliseconds.
    pub ms: f64,
}

/// The queries recorded for one request.
pub type QueryLog = Arc<Mutex<Vec<QueryRecord>>>;

const MAX_QUERIES: usize = 200;

tokio::task_local! {
    static QUERY_LOG: QueryLog;
}

/// Record a query if the current task is collecting them.
pub fn record_query(sql: &str, ms: f64) {
    let _ = QUERY_LOG.try_with(|log| {
        if let Ok(mut l) = log.lock() {
            if l.len() < MAX_QUERIES {
                l.push(QueryRecord { sql: sql.to_string(), ms });
            }
        }
    });
}

/// Run `fut` while collecting queries into `log`.
pub async fn collect_queries<F: Future>(log: QueryLog, fut: F) -> F::Output {
    QUERY_LOG.scope(log, fut).await
}
