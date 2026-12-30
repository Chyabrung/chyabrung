//! Development diagnostics: what each request asked the database.
//!
//! In development every request records its SQL statements. A failed request
//! lists them on its error page, and [`performance`](crate::performance)
//! looks for queries that repeat. In production nothing is recorded.

use std::backtrace::Backtrace;
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard};

/// A recorded query.
#[derive(Debug, Clone)]
pub struct QueryRecord {
    /// SQL text.
    pub sql: String,
    /// Equal for two runs of the same SQL with the same values.
    pub values: u64,
    /// Rows read or changed.
    pub rows: usize,
    /// Duration in milliseconds.
    pub ms: f64,
    /// Where it ran; kept for the second run of the same SQL.
    pub(crate) trace: Option<Arc<Backtrace>>,
}

impl QueryRecord {
    /// A record of one query.
    pub fn new(sql: impl Into<String>, values: u64, rows: usize, ms: f64) -> Self {
        Self { sql: sql.into(), values, rows, ms, trace: None }
    }
}

/// A relation of a model, as the SQL of a query for it looks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedRelation {
    /// Relation name (`author`).
    pub name: &'static str,
    /// The table whose column is compared.
    pub table: &'static str,
    /// The column compared with the model's key.
    pub column: String,
}

/// A model of which the request loaded several rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedModel {
    /// Type name (`Post`).
    pub name: &'static str,
    /// Its relations.
    pub relations: Vec<LoadedRelation>,
}

/// What one request asked the database.
#[derive(Debug, Clone, Default)]
pub struct Queries {
    /// The queries, in order.
    pub all: Vec<QueryRecord>,
    /// Models loaded as lists.
    pub models: Vec<LoadedModel>,
}

/// The queries of one request, filled while it runs.
#[derive(Debug, Clone, Default)]
pub struct QueryLog(Arc<Mutex<Queries>>);

impl QueryLog {
    fn lock(&self) -> MutexGuard<'_, Queries> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// What was recorded so far.
    pub fn queries(&self) -> Queries {
        self.lock().clone()
    }
}

const MAX_QUERIES: usize = 1000;

tokio::task_local! {
    static QUERY_LOG: QueryLog;
}

/// Whether the current task records its queries.
pub fn is_recording() -> bool {
    QUERY_LOG.try_with(|_| ()).is_ok()
}

/// Record a query if the current task is collecting them.
pub fn record_query(query: impl FnOnce() -> QueryRecord) {
    let _ = QUERY_LOG.try_with(|log| {
        let mut log = log.lock();
        if log.all.len() >= MAX_QUERIES {
            return;
        }
        let mut query = query();
        // Taking a trace is cheap; finding its lines is not and happens later.
        if log.all.iter().filter(|q| q.sql == query.sql).count() == 1 {
            query.trace = Some(Arc::new(Backtrace::force_capture()));
        }
        log.all.push(query);
    });
}

/// Record that several rows of a model were loaded, to name its relation when
/// the request then loads that relation row by row.
pub fn record_model(model: impl FnOnce() -> LoadedModel) {
    let _ = QUERY_LOG.try_with(|log| {
        let model = model();
        let mut log = log.lock();
        if !log.models.contains(&model) {
            log.models.push(model);
        }
    });
}

/// Run `fut` while collecting queries into `log`.
pub async fn collect_queries<F: Future>(log: QueryLog, fut: F) -> F::Output {
    QUERY_LOG.scope(log, fut).await
}
