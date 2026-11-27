//! Connections, pooling, raw queries and transactions.

use crate::de::{from_row, Row};
use crate::dialect::Dialect;
use crate::query::QueryBuilder;
use crate::value::Value;
use chyabrung_core::{Error, Result};
use serde::de::DeserializeOwned;
use sqlx::any::{AnyPoolOptions, AnyQueryResult, AnyRow};
use sqlx::{Any, AnyPool, Column, Row as _, ValueRef};
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;

/// Options for opening a connection pool.
#[derive(Debug, Clone)]
pub struct DbOptions {
    /// Maximum pool size.
    pub max_connections: u32,
    /// Minimum idle connections.
    pub min_connections: u32,
    /// Timeout for acquiring a connection.
    pub acquire_timeout: Duration,
    /// Log every SQL statement at debug level.
    pub log_queries: bool,
}

impl Default for DbOptions {
    fn default() -> Self {
        Self {
            max_connections: 10,
            min_connections: 0,
            acquire_timeout: Duration::from_secs(10),
            log_queries: true,
        }
    }
}

/// Map an SQLx error to a framework error with a sensible status.
pub fn db_err(e: sqlx::Error) -> Error {
    match &e {
        sqlx::Error::RowNotFound => Error::not_found("Record not found"),
        sqlx::Error::Database(d) if d.is_unique_violation() => {
            Error::conflict(format!("A record with this value already exists: {}", d.message()))
        }
        sqlx::Error::Database(d) if d.is_foreign_key_violation() => {
            Error::conflict(format!("Related record constraint failed: {}", d.message()))
        }
        sqlx::Error::PoolTimedOut => Error::unavailable("Database connection pool timed out").with_source(e),
        _ => Error::internal(format!("Database error: {e}")).with_source(e),
    }
}

/// Where queries are executed: the pool, or an open transaction.
#[derive(Clone)]
pub(crate) enum Executor {
    Pool(AnyPool),
    Tx(Arc<Mutex<Option<sqlx::Transaction<'static, Any>>>>),
    Disconnected(Arc<str>),
}

fn bind_all<'q>(
    mut q: sqlx::query::Query<'q, Any, sqlx::any::AnyArguments<'q>>,
    binds: &[Value],
) -> sqlx::query::Query<'q, Any, sqlx::any::AnyArguments<'q>> {
    for v in binds {
        q = match v {
            Value::Null => q.bind(None::<String>),
            Value::Bool(b) => q.bind(*b),
            Value::Int(i) => q.bind(*i),
            Value::Float(f) => q.bind(*f),
            Value::Text(s) => q.bind(s.clone()),
            Value::Bytes(b) => q.bind(b.clone()),
        };
    }
    q
}

/// Convert an `AnyRow` into a [`Row`].
pub(crate) fn convert_row(row: &AnyRow) -> Row {
    let mut out = Vec::with_capacity(row.columns().len());
    for (i, col) in row.columns().iter().enumerate() {
        let name = col.name().to_string();
        let is_null = row.try_get_raw(i).map(|v| v.is_null()).unwrap_or(true);
        let value = if is_null {
            Value::Null
        } else if let Ok(v) = row.try_get::<i64, _>(i) {
            Value::Int(v)
        } else if let Ok(v) = row.try_get::<f64, _>(i) {
            Value::Float(v)
        } else if let Ok(v) = row.try_get::<String, _>(i) {
            Value::Text(v)
        } else if let Ok(v) = row.try_get::<bool, _>(i) {
            Value::Bool(v)
        } else if let Ok(v) = row.try_get::<Vec<u8>, _>(i) {
            Value::Bytes(v)
        } else if let Ok(v) = row.try_get::<i32, _>(i) {
            Value::Int(v as i64)
        } else if let Ok(v) = row.try_get::<f32, _>(i) {
            Value::Float(v as f64)
        } else {
            tracing::warn!(column = %name, "unsupported column type; returning NULL");
            Value::Null
        };
        out.push((name, value));
    }
    out
}

impl Executor {
    pub(crate) async fn execute(&self, sql: &str, binds: &[Value], log: bool) -> Result<AnyQueryResult> {
        if log {
            tracing::debug!(target: "chyabrung::sql", sql, binds = ?binds);
        }
        let q = bind_all(sqlx::query::<Any>(sql), binds);
        match self {
            Executor::Pool(p) => q.execute(p).await.map_err(db_err),
            Executor::Tx(tx) => {
                let mut guard = tx.lock().await;
                let t = guard.as_mut().ok_or_else(|| Error::internal("Transaction already finished"))?;
                q.execute(&mut **t).await.map_err(db_err)
            }
            Executor::Disconnected(why) => Err(Error::unavailable(format!("Database is not connected: {why}"))),
        }
    }

    pub(crate) async fn fetch(&self, sql: &str, binds: &[Value], log: bool) -> Result<Vec<Row>> {
        if log {
            tracing::debug!(target: "chyabrung::sql", sql, binds = ?binds);
        }
        let q = bind_all(sqlx::query::<Any>(sql), binds);
        let rows = match self {
            Executor::Pool(p) => q.fetch_all(p).await.map_err(db_err)?,
            Executor::Tx(tx) => {
                let mut guard = tx.lock().await;
                let t = guard.as_mut().ok_or_else(|| Error::internal("Transaction already finished"))?;
                q.fetch_all(&mut **t).await.map_err(db_err)?
            }
            Executor::Disconnected(why) => {
                return Err(Error::unavailable(format!("Database is not connected: {why}")))
            }
        };
        Ok(rows.iter().map(convert_row).collect())
    }

    pub(crate) async fn execute_script(&self, sql: &str) -> Result<()> {
        match self {
            Executor::Pool(p) => sqlx::raw_sql(sql).execute(p).await.map(|_| ()).map_err(db_err),
            Executor::Tx(tx) => {
                let mut guard = tx.lock().await;
                let t = guard.as_mut().ok_or_else(|| Error::internal("Transaction already finished"))?;
                sqlx::raw_sql(sql).execute(&mut **t).await.map(|_| ()).map_err(db_err)
            }
            Executor::Disconnected(why) => Err(Error::unavailable(format!("Database is not connected: {why}"))),
        }
    }
}

/// A database handle: a connection pool plus its dialect. Cheap to clone;
/// register it with `App::state(db)` and extract it with `State<Db>`.
///
/// ```no_run
/// # use chyabrung_db::Db;
/// # async fn run() -> chyabrung_core::Result<()> {
/// let db = Db::connect("sqlite://app.db").await?;
/// let users: Vec<serde_json::Value> = db.table("users").where_("active", true).get().await?;
/// # Ok(()) }
/// ```
#[derive(Clone)]
pub struct Db {
    pub(crate) exec: Executor,
    pub(crate) dialect: Dialect,
    pub(crate) log: bool,
}

impl std::fmt::Debug for Db {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Db").field("dialect", &self.dialect).finish_non_exhaustive()
    }
}

fn normalize_url(url: &str, dialect: Dialect) -> String {
    // `sqlite://C:/dir/app.db` (Windows drive letter) -> `sqlite:C:/dir/app.db`
    if let Some(rest) = url.strip_prefix("sqlite://") {
        let b = rest.as_bytes();
        if b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'/' || b[2] == b'\\') {
            return normalize_url(&format!("sqlite:{rest}"), dialect);
        }
    }
    if dialect == Dialect::Sqlite && !url.contains(":memory:") && !url.contains("mode=") {
        let sep = if url.contains('?') { '&' } else { '?' };
        return format!("{url}{sep}mode=rwc");
    }
    url.to_string()
}

impl Db {
    /// Connect to a database URL (`postgres://`, `mysql://`, `sqlite://`).
    pub async fn connect(url: &str) -> Result<Db> {
        Self::connect_with(url, DbOptions::default()).await
    }

    /// Connect with custom pool options.
    pub async fn connect_with(url: &str, opts: DbOptions) -> Result<Db> {
        sqlx::any::install_default_drivers();
        let dialect = Dialect::from_url(url).ok_or_else(|| {
            Error::internal(format!(
                "Unsupported database URL `{}`: expected postgres://, mysql:// or sqlite://",
                redact(url)
            ))
        })?;
        let memory = url.contains(":memory:");
        let mut pool = AnyPoolOptions::new()
            .max_connections(if memory { 1 } else { opts.max_connections })
            .min_connections(if memory { 1 } else { opts.min_connections })
            .acquire_timeout(opts.acquire_timeout);
        if memory {
            pool = pool.idle_timeout(None).max_lifetime(None);
        }
        let pool = pool.connect(&normalize_url(url, dialect)).await.map_err(|e| {
            let hint = match dialect {
                Dialect::Sqlite => " (is the chyabrung `sqlite` feature enabled and the directory writable?)",
                Dialect::Postgres => " (is the `postgres` feature enabled and the server running?)",
                Dialect::MySql => " (is the `mysql` feature enabled and the server running?)",
            };
            Error::unavailable(format!("Could not connect to {}: {e}{hint}", redact(url))).with_source(e)
        })?;
        Ok(Db { exec: Executor::Pool(pool), dialect, log: opts.log_queries })
    }

    /// Connect using `DATABASE_URL` (loaded from `.env` if present).
    ///
    /// Never fails: if the variable is missing or the connection fails, the
    /// error is logged and every query returns a `503` explaining why. Use
    /// [`Db::try_connect_env`] to handle the error at startup.
    pub async fn connect_env() -> Db {
        match Self::try_connect_env().await {
            Ok(db) => db,
            Err(e) => {
                tracing::error!("{}", e.message());
                Db::disconnected(e.message())
            }
        }
    }

    /// Connect using `DATABASE_URL`, returning errors.
    pub async fn try_connect_env() -> Result<Db> {
        chyabrung_core::config::load_dotenv();
        let url = std::env::var("DATABASE_URL").map_err(|_| {
            Error::internal("DATABASE_URL is not set. Add e.g. `DATABASE_URL=sqlite://app.db` to your .env file")
        })?;
        Self::connect(&url).await
    }

    /// A fresh in-memory SQLite database (great for tests).
    pub async fn memory() -> Result<Db> {
        Self::connect("sqlite::memory:").await
    }

    /// A handle whose queries all fail with `reason`.
    pub fn disconnected(reason: impl Into<String>) -> Db {
        let reason: String = reason.into();
        Db { exec: Executor::Disconnected(reason.into()), dialect: Dialect::Sqlite, log: false }
    }

    /// Whether this handle has a live pool.
    pub fn is_connected(&self) -> bool {
        !matches!(self.exec, Executor::Disconnected(_))
    }

    /// The SQL dialect.
    pub fn dialect(&self) -> Dialect {
        self.dialect
    }

    /// The underlying SQLx pool (for advanced use).
    pub fn pool(&self) -> Option<&AnyPool> {
        match &self.exec {
            Executor::Pool(p) => Some(p),
            _ => None,
        }
    }

    /// Start a query on a table.
    pub fn table(&self, name: &str) -> QueryBuilder {
        QueryBuilder::new(self.clone(), name)
    }

    /// Execute a statement with `?` placeholders. Returns affected rows.
    pub async fn execute(&self, sql: &str, binds: impl IntoIterator<Item = impl Into<Value>>) -> Result<u64> {
        let binds: Vec<Value> = binds.into_iter().map(Into::into).collect();
        let sql = self.dialect.convert_placeholders(sql);
        Ok(self.exec.execute(&sql, &binds, self.log).await?.rows_affected())
    }

    /// Run a query with `?` placeholders and deserialize all rows.
    pub async fn select<T: DeserializeOwned>(
        &self,
        sql: &str,
        binds: impl IntoIterator<Item = impl Into<Value>>,
    ) -> Result<Vec<T>> {
        let binds: Vec<Value> = binds.into_iter().map(Into::into).collect();
        let sql = self.dialect.convert_placeholders(sql);
        let rows = self.exec.fetch(&sql, &binds, self.log).await?;
        rows.into_iter().map(|r| from_row(r).map_err(row_err::<T>)).collect()
    }

    /// Run a query and return the first row, if any.
    pub async fn select_one<T: DeserializeOwned>(
        &self,
        sql: &str,
        binds: impl IntoIterator<Item = impl Into<Value>>,
    ) -> Result<Option<T>> {
        Ok(self.select(sql, binds).await?.into_iter().next())
    }

    /// Execute a multi-statement SQL script (no bindings).
    pub async fn execute_script(&self, sql: &str) -> Result<()> {
        self.exec.execute_script(sql).await
    }

    /// Begin a transaction. Call [`Tx::commit`] or [`Tx::rollback`];
    /// dropping it without committing rolls back.
    pub async fn begin(&self) -> Result<Tx> {
        match &self.exec {
            Executor::Pool(p) => {
                let t = p.begin().await.map_err(db_err)?;
                Ok(Tx {
                    db: Db { exec: Executor::Tx(Arc::new(Mutex::new(Some(t)))), dialect: self.dialect, log: self.log },
                })
            }
            Executor::Tx(_) => Err(Error::internal("Nested transactions are not supported")),
            Executor::Disconnected(why) => Err(Error::unavailable(format!("Database is not connected: {why}"))),
        }
    }

    /// Run `f` in a transaction: commit on `Ok`, roll back on `Err`.
    ///
    /// ```no_run
    /// # use chyabrung_db::Db;
    /// # async fn run(db: Db) -> chyabrung_core::Result<()> {
    /// db.transaction(|tx| async move {
    ///     tx.table("accounts").where_("id", 1).decrement("balance", 10).await?;
    ///     tx.table("accounts").where_("id", 2).increment("balance", 10).await?;
    ///     Ok(())
    /// }).await?;
    /// # Ok(()) }
    /// ```
    pub async fn transaction<T, F, Fut>(&self, f: F) -> Result<T>
    where
        F: FnOnce(Db) -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        let tx = self.begin().await?;
        match f(tx.db.clone()).await {
            Ok(v) => {
                tx.commit().await?;
                Ok(v)
            }
            Err(e) => {
                if let Err(re) = tx.rollback().await {
                    tracing::error!("rollback failed: {re}");
                }
                Err(e)
            }
        }
    }

    /// Close the pool.
    pub async fn close(&self) {
        if let Executor::Pool(p) = &self.exec {
            p.close().await;
        }
    }
}

/// An open transaction. Use [`Tx::db`] (or deref) to run queries in it.
pub struct Tx {
    db: Db,
}

impl std::fmt::Debug for Tx {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tx").finish_non_exhaustive()
    }
}

impl std::ops::Deref for Tx {
    type Target = Db;
    fn deref(&self) -> &Db {
        &self.db
    }
}

impl Tx {
    /// A `Db` handle bound to this transaction.
    pub fn db(&self) -> Db {
        self.db.clone()
    }

    async fn take(&self) -> Result<sqlx::Transaction<'static, Any>> {
        match &self.db.exec {
            Executor::Tx(t) => t.lock().await.take().ok_or_else(|| Error::internal("Transaction already finished")),
            _ => Err(Error::internal("Not a transaction")),
        }
    }

    /// Commit.
    pub async fn commit(self) -> Result<()> {
        self.take().await?.commit().await.map_err(db_err)
    }

    /// Roll back.
    pub async fn rollback(self) -> Result<()> {
        self.take().await?.rollback().await.map_err(db_err)
    }
}

pub(crate) fn row_err<T>(e: crate::de::RowError) -> Error {
    Error::internal(format!("Failed to map database row to `{}`: {e}", std::any::type_name::<T>()))
}

fn redact(url: &str) -> String {
    match (url.find("://"), url.rfind('@')) {
        (Some(s), Some(at)) if at > s => format!("{}://***@{}", &url[..s], &url[at + 1..]),
        _ => url.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_passwords() {
        assert_eq!(redact("postgres://u:secret@host/db"), "postgres://***@host/db");
        assert_eq!(redact("sqlite://a.db"), "sqlite://a.db");
    }

    #[test]
    fn sqlite_url_gets_rwc() {
        assert_eq!(normalize_url("sqlite://a.db", Dialect::Sqlite), "sqlite://a.db?mode=rwc");
        assert_eq!(normalize_url("sqlite::memory:", Dialect::Sqlite), "sqlite::memory:");
    }
}
