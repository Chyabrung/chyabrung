//! Connections, pooling, raw queries and transactions.
//!
//! Each database uses SQLx's native driver (enabled by the `sqlite`,
//! `postgres` and `mysql` features), so every column type can be read:
//! timestamps, dates, UUIDs, JSON/JSONB, NUMERIC/DECIMAL, unsigned integers
//! and Postgres arrays all map to [`Value`]s.

use crate::de::{from_row, Row};
use crate::dialect::Dialect;
use crate::query::QueryBuilder;
use crate::value::Value;
use chyabrung_core::{Error, Result};
use serde::de::DeserializeOwned;
#[allow(unused_imports)]
use sqlx::types::time::{Date, OffsetDateTime, PrimitiveDateTime, Time};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

type Boxed<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Hides the type of a driver's future. They are nested so deep that the async
/// code of an app could otherwise reach the compiler's limit.
fn boxed<'a, T>(future: impl Future<Output = T> + Send + 'a) -> Boxed<'a, T> {
    Box::pin(future)
}

tokio::task_local! {
    static SCOPED_DB: Option<Db>;
}

pub(crate) fn scoped_db() -> Option<Db> {
    SCOPED_DB.try_with(Clone::clone).ok().flatten()
}

/// The global default database (see [`Db::current`]).
static GLOBAL_DB: std::sync::RwLock<Option<Db>> = std::sync::RwLock::new(None);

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
            // The database's own message names tables, columns and values.
            Error::conflict("A record with this value already exists").with_source(e)
        }
        sqlx::Error::Database(d) if d.is_foreign_key_violation() => {
            Error::conflict("This is still used by, or refers to, another record that is missing").with_source(e)
        }
        sqlx::Error::PoolTimedOut => Error::unavailable("Database connection pool timed out").with_source(e),
        sqlx::Error::Database(d) if lacks_search_index(d.message()) => Error::internal(format!(
            "Searching needs a search index. Make one with `chy make:search <table> -c <columns>`, then run `chy db:migrate` ({e})"
        ))
        .with_source(e),
        _ => Error::internal(format!("Database error: {e}")).with_source(e),
    }
}

/// SQLite searches a table of its own, MySQL a `FULLTEXT` index.
fn lacks_search_index(message: &str) -> bool {
    message.starts_with("no such table") && message.ends_with("_fts") || message.contains("Can't find FULLTEXT index")
}

/// Result of a write statement.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct ExecResult {
    pub rows_affected: u64,
    pub last_insert_id: Option<i64>,
}

type TxSlot<DB> = Arc<Slot<DB>>;

/// The connection of an open transaction, and the transactions inside it.
pub(crate) struct Slot<DB: sqlx::Database> {
    tx: Mutex<Option<sqlx::Transaction<'static, DB>>>,
    inner: std::sync::Mutex<Savepoints>,
    #[cfg_attr(not(any(feature = "postgres", feature = "mysql")), allow(dead_code))]
    failed: std::sync::Mutex<Option<Failed>>,
}

/// The last statement that failed in a transaction.
#[derive(Clone)]
struct Failed {
    message: String,
    /// MySQL undid the whole transaction, to end a deadlock.
    ended: bool,
}

impl Failed {
    fn error(&self) -> Error {
        let why = if self.ended {
            "the database undid all of it to end a deadlock. Run the transaction again"
        } else {
            "a statement in it failed, and PostgreSQL then saves none of it. Return that error, or run the statement that may fail in a `tx.transaction(..)` of its own"
        };
        Error::internal(format!("The transaction was not saved: {why} ({})", self.message))
    }
}

impl<DB: sqlx::Database> Slot<DB> {
    fn new(tx: sqlx::Transaction<'static, DB>) -> Arc<Self> {
        Arc::new(Self { tx: Mutex::new(Some(tx)), inner: Default::default(), failed: Default::default() })
    }

    #[cfg(any(feature = "postgres", feature = "mysql"))]
    fn failed(&self) -> Option<Failed> {
        self.failed.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Without its transaction, a statement would be saved on its own.
    #[cfg(feature = "mysql")]
    fn check(&self) -> Result<()> {
        self.failed().filter(|failed| failed.ended).map_or(Ok(()), |failed| Err(failed.error()))
    }

    #[cfg(any(feature = "postgres", feature = "mysql"))]
    fn note<T>(&self, result: &Result<T>) {
        if let Err(e) = result {
            let code = match e.downcast_ref::<sqlx::Error>() {
                Some(sqlx::Error::Database(d)) => d.code(),
                _ => None,
            };
            let ended = DB::NAME == "MySQL" && code.as_deref() == Some("40001");
            *self.failed.lock().unwrap_or_else(|e| e.into_inner()) = Some(Failed { message: e.to_string(), ended });
        }
    }
}

/// Transactions inside a transaction are savepoints.
#[derive(Default)]
struct Savepoints {
    last: u64,
    /// The open ones, the innermost last.
    open: Vec<u64>,
    /// Dropped without an end: undone before the next statement.
    dropped: Vec<u64>,
}

impl Savepoints {
    /// Close `id` and the ones opened after it. Returns `false` if it is not open.
    fn close(&mut self, id: u64) -> bool {
        let at = self.open.iter().position(|open| *open == id);
        if let Some(at) = at {
            self.open.truncate(at);
        }
        at.is_some()
    }
}

macro_rules! undo_dropped {
    ($slot:expr, $t:expr) => {{
        let dropped = std::mem::take(&mut $slot.inner.lock().unwrap_or_else(|e| e.into_inner()).dropped);
        for id in dropped {
            let sql = sqlx::AssertSqlSafe(format!("ROLLBACK TO SAVEPOINT chy_{id}"));
            sqlx::raw_sql(sql).execute(&mut **$t).await.map_err(db_err)?;
        }
    }};
}

/// Where queries are executed: a native pool, an open transaction, or nowhere.
#[derive(Clone)]
pub(crate) enum Executor {
    #[cfg(feature = "sqlite")]
    Sqlite(sqlx::SqlitePool),
    #[cfg(feature = "sqlite")]
    SqliteTx(TxSlot<sqlx::Sqlite>),
    #[cfg(feature = "postgres")]
    Pg(sqlx::PgPool),
    #[cfg(feature = "postgres")]
    PgTx(TxSlot<sqlx::Postgres>),
    #[cfg(feature = "mysql")]
    MySql(sqlx::MySqlPool),
    #[cfg(feature = "mysql")]
    MySqlTx(TxSlot<sqlx::MySql>),
    Disconnected(Arc<str>),
}

fn not_connected(why: &str) -> Error {
    Error::unavailable(format!("Database is not connected: {why}"))
}

fn tx_done() -> Error {
    Error::internal("Transaction already finished")
}

/// Bind [`Value`]s to a query (works for every driver).
macro_rules! bind_all {
    ($q:expr, $binds:expr) => {{
        let mut q = $q;
        for v in $binds.iter() {
            q = match v {
                Value::Null => q.bind(None::<String>),
                Value::Bool(b) => q.bind(*b),
                Value::Int(i) => q.bind(*i),
                Value::Float(f) => q.bind(*f),
                Value::Text(s) => q.bind(s.clone()),
                Value::Bytes(b) => q.bind(b.clone()),
                Value::Json(j) => q.bind(j.to_string()),
            };
        }
        q
    }};
}

/// Run `$body` against whichever executor is active. Inside the body, `$e`
/// is the pool or connection and `Driver` the SQLx database type.
macro_rules! on_executor {
    ($exec:expr, $e:ident => $body:expr) => {
        match $exec {
            #[cfg(feature = "sqlite")]
            Executor::Sqlite(pool) => {
                #[allow(dead_code)]
                type Driver = sqlx::Sqlite;
                let $e = pool;
                $body
            }
            #[cfg(feature = "sqlite")]
            Executor::SqliteTx(tx) => {
                #[allow(dead_code)]
                type Driver = sqlx::Sqlite;
                let mut guard = tx.tx.lock().await;
                let t = guard.as_mut().ok_or_else(tx_done)?;
                undo_dropped!(tx, t);
                let $e = &mut **t;
                $body
            }
            #[cfg(feature = "postgres")]
            Executor::Pg(pool) => {
                #[allow(dead_code)]
                type Driver = sqlx::Postgres;
                let $e = pool;
                $body
            }
            #[cfg(feature = "postgres")]
            Executor::PgTx(tx) => {
                #[allow(dead_code)]
                type Driver = sqlx::Postgres;
                let mut guard = tx.tx.lock().await;
                let t = guard.as_mut().ok_or_else(tx_done)?;
                undo_dropped!(tx, t);
                let $e = &mut **t;
                let done = $body;
                tx.note(&done);
                done
            }
            #[cfg(feature = "mysql")]
            Executor::MySql(pool) => {
                #[allow(dead_code)]
                type Driver = sqlx::MySql;
                let $e = pool;
                $body
            }
            #[cfg(feature = "mysql")]
            Executor::MySqlTx(tx) => {
                #[allow(dead_code)]
                type Driver = sqlx::MySql;
                let mut guard = tx.tx.lock().await;
                tx.check()?;
                let t = guard.as_mut().ok_or_else(tx_done)?;
                undo_dropped!(tx, t);
                let $e = &mut **t;
                let done = $body;
                tx.note(&done);
                done
            }
            Executor::Disconnected(why) => Err(not_connected(why)),
        }
    };
}

/// Driver-specific conversions into framework types.
trait NativeResult {
    fn into_exec(self) -> ExecResult;
}

#[cfg(feature = "sqlite")]
impl NativeResult for sqlx::sqlite::SqliteQueryResult {
    fn into_exec(self) -> ExecResult {
        ExecResult { rows_affected: self.rows_affected(), last_insert_id: Some(self.last_insert_rowid()) }
    }
}

#[cfg(feature = "postgres")]
impl NativeResult for sqlx::postgres::PgQueryResult {
    fn into_exec(self) -> ExecResult {
        ExecResult { rows_affected: self.rows_affected(), last_insert_id: None }
    }
}

#[cfg(feature = "mysql")]
impl NativeResult for sqlx::mysql::MySqlQueryResult {
    fn into_exec(self) -> ExecResult {
        ExecResult { rows_affected: self.rows_affected(), last_insert_id: Some(self.last_insert_id() as i64) }
    }
}

/// A column of a result: the same for all its rows.
struct Head {
    name: Arc<str>,
    /// The type's name in upper case.
    ty: String,
}

trait NativeRow: sqlx::Row {
    fn convert(&self, heads: &[Head]) -> Row;

    fn heads(&self) -> Vec<Head> {
        use sqlx::{Column, TypeInfo};
        self.columns().iter().map(|c| Head { name: c.name().into(), ty: c.type_info().name().to_ascii_uppercase() }).collect()
    }

    fn has(&self, heads: &[Head]) -> bool {
        use sqlx::{Column, TypeInfo};
        let same = |(c, head): (&SqlxColumn<Self>, &Head)| c.name() == &*head.name && c.type_info().name().eq_ignore_ascii_case(&head.ty);
        self.columns().len() == heads.len() && self.columns().iter().zip(heads).all(same)
    }
}

type SqlxColumn<R> = <<R as sqlx::Row>::Database as sqlx::Database>::Column;

fn convert_all<R: NativeRow>(rows: &[R]) -> Vec<Row> {
    let mut heads = Vec::new();
    rows.iter()
        .map(|row| {
            // One statement can have several results, such as a MySQL `CALL`.
            if !row.has(&heads) {
                heads = row.heads();
            }
            row.convert(&heads)
        })
        .collect()
}

/// Try decoding a column as each listed type; the first success becomes a `Value`.
macro_rules! try_decode {
    ($row:expr, $i:expr, $( $t:ty => $map:expr ),+ $(,)?) => {{
        let mut out: Option<Value> = None;
        $(
            if out.is_none() {
                if let Ok(v) = sqlx::Row::try_get::<$t, _>($row, $i) {
                    #[allow(clippy::redundant_closure_call)]
                    { out = Some(($map)(v)); }
                }
            }
        )+
        out
    }};
}

#[allow(dead_code)]
fn rfc3339(v: OffsetDateTime) -> Value {
    let utc = v.to_offset(sqlx::types::time::UtcOffset::UTC);
    Value::Text(format!("{}T{}Z", date_text(utc.date()), time_text(utc.time())))
}

#[allow(dead_code)]
fn date_text(d: Date) -> String {
    format!("{:04}-{:02}-{:02}", d.year(), u8::from(d.month()), d.day())
}

/// `08:30:00`, with 3, 6 or 9 decimals when there are any.
#[allow(dead_code)]
fn time_text(t: Time) -> String {
    let whole = format!("{:02}:{:02}:{:02}", t.hour(), t.minute(), t.second());
    match t.nanosecond() {
        0 => whole,
        n if n % 1_000_000 == 0 => format!("{whole}.{:03}", n / 1_000_000),
        n if n % 1_000 == 0 => format!("{whole}.{:06}", n / 1_000),
        n => format!("{whole}.{n:09}"),
    }
}

#[allow(dead_code)]
fn naive_dt(v: PrimitiveDateTime) -> Value {
    Value::Text(format!("{}T{}", date_text(v.date()), time_text(v.time())))
}

/// A PostgreSQL `NUMERIC` as text, with every digit it has.
#[cfg(feature = "postgres")]
fn numeric_text(row: &sqlx::postgres::PgRow, i: usize) -> Option<String> {
    use sqlx::Row as _;
    let raw = row.try_get_raw(i).ok()?;
    if raw.format() == sqlx::postgres::PgValueFormat::Text {
        return raw.as_str().ok().map(str::to_owned);
    }
    numeric_digits(raw.as_bytes().ok()?)
}

/// Count of digits, weight of the first, sign and decimals, then the digits in base 10000.
#[cfg(feature = "postgres")]
pub(crate) fn numeric_digits(raw: &[u8]) -> Option<String> {
    let mut parts = raw.as_chunks::<2>().0.iter().map(|b| u16::from_be_bytes(*b));
    let (_, weight, sign, decimals) = (parts.next()?, parts.next()? as i16, parts.next()?, parts.next()?);
    let mut out = match sign {
        0 => String::new(),
        0x4000 => "-".to_string(),
        0xC000 => return Some("NaN".into()),
        0xD000 => return Some("Infinity".into()),
        0xF000 => return Some("-Infinity".into()),
        _ => return None,
    };
    let digits: Vec<u16> = parts.collect();
    let digit = |at: i32| usize::try_from(at).ok().and_then(|at| digits.get(at)).copied().unwrap_or(0);
    let weight = i32::from(weight);
    out.push_str(&digit(if weight < 0 { -1 } else { 0 }).to_string());
    (1..=weight).for_each(|at| out.push_str(&format!("{:04}", digit(at))));
    if decimals > 0 {
        let groups = i32::from(decimals.div_ceil(4));
        let all: String = (1..=groups).map(|n| format!("{:04}", digit(weight + n))).collect();
        out.push('.');
        out.push_str(&all[..usize::from(decimals)]);
    }
    Some(out)
}

/// A MySQL `TIME` that is not a time of the day: `-01:30:00` or `100:00:00`.
#[cfg(feature = "mysql")]
fn long_time(v: sqlx::mysql::types::MySqlTime) -> Value {
    let text = v.to_string();
    let (sign, text) = text.strip_prefix('-').map_or(("", text.as_str()), |rest| ("-", rest));
    let zero = if text.find(':') == Some(1) { "0" } else { "" };
    Value::Text(format!("{sign}{zero}{text}"))
}

fn is_null<R: sqlx::Row>(row: &R, i: usize) -> bool
where
    usize: sqlx::ColumnIndex<R>,
{
    use sqlx::ValueRef;
    row.try_get_raw(i).map(|v| v.is_null()).unwrap_or(true)
}

fn unsupported(name: &str, ty: &str) -> Value {
    tracing::warn!(column = %name, r#type = %ty, "unsupported column type; returning NULL (cast it in SQL, e.g. col::text)");
    Value::Null
}

#[cfg(feature = "sqlite")]
impl NativeRow for sqlx::sqlite::SqliteRow {
    fn convert(&self, heads: &[Head]) -> Row {
        use sqlx::{Row as _, TypeInfo, ValueRef};
        let mut out = Vec::with_capacity(self.columns().len());
        for (i, head) in heads.iter().enumerate() {
            if is_null(self, i) {
                out.push((head.name.clone(), Value::Null));
                continue;
            }
            let v = match head.ty.as_str() {
                "BOOLEAN" | "BOOL" => try_decode!(self, i, bool => Value::Bool, i64 => Value::Int),
                "REAL" | "FLOAT" | "DOUBLE" => try_decode!(self, i, f64 => Value::Float),
                "BLOB" => try_decode!(self, i, Vec<u8> => Value::Bytes),
                // SQLite says what each value is. Trying numbers first would make an error for each.
                _ if self.try_get_raw(i).is_ok_and(|v| v.type_info().name() == "TEXT") => try_decode!(self, i, String => Value::Text),
                _ => None,
            }
            .or_else(|| {
                try_decode!(self, i,
                    i64 => Value::Int,
                    f64 => Value::Float,
                    String => Value::Text,
                    Vec<u8> => Value::Bytes,
                )
            })
            .unwrap_or_else(|| unsupported(&head.name, &head.ty));
            out.push((head.name.clone(), v));
        }
        out
    }
}

#[cfg(feature = "postgres")]
impl NativeRow for sqlx::postgres::PgRow {
    fn convert(&self, heads: &[Head]) -> Row {
        use sqlx::types::Uuid;
        use sqlx::{Column, Row as _};
        let mut out = Vec::with_capacity(self.columns().len());
        for (i, (col, head)) in self.columns().iter().zip(heads).enumerate() {
            if is_null(self, i) {
                out.push((head.name.clone(), Value::Null));
                continue;
            }
            let v = match head.ty.as_str() {
                "INT2" | "SMALLINT" | "SMALLSERIAL" => try_decode!(self, i, i16 => |v: i16| Value::Int(v.into())),
                "INT4" | "INT" | "INTEGER" | "SERIAL" => try_decode!(self, i, i32 => |v: i32| Value::Int(v.into())),
                "INT8" | "BIGINT" | "BIGSERIAL" => try_decode!(self, i, i64 => Value::Int),
                "OID" => try_decode!(self, i, sqlx::postgres::types::Oid => |v: sqlx::postgres::types::Oid| Value::Int(v.0.into())),
                "FLOAT4" | "REAL" => try_decode!(self, i, f32 => |v: f32| Value::Float(v.into())),
                "FLOAT8" | "DOUBLE PRECISION" => try_decode!(self, i, f64 => Value::Float),
                "NUMERIC" => numeric_text(self, i).map(Value::Text),
                "BOOL" | "BOOLEAN" => try_decode!(self, i, bool => Value::Bool),
                "BYTEA" => try_decode!(self, i, Vec<u8> => Value::Bytes),
                "UUID" => try_decode!(self, i, Uuid => |v: Uuid| Value::Text(v.to_string())),
                "JSON" | "JSONB" => try_decode!(self, i, serde_json::Value => Value::Json),
                _ if matches!(col.type_info().kind(), sqlx::postgres::PgTypeKind::Enum(_)) => {
                    self.try_get_unchecked::<String, _>(i).ok().map(Value::Text)
                }
                _ => None,
            }
            .or_else(|| {
                let raw = self.try_get_raw(i).ok().filter(|raw| raw.format() == sqlx::postgres::PgValueFormat::Binary)?;
                crate::pg_types::decode(col.type_info(), raw.as_bytes().ok()?).map(Value::from_json)
            })
            .or_else(|| try_decode!(self, i, String => Value::Text))
            .unwrap_or_else(|| unsupported(&head.name, &head.ty));
            out.push((head.name.clone(), v));
        }
        out
    }
}

#[cfg(feature = "mysql")]
impl NativeRow for sqlx::mysql::MySqlRow {
    fn convert(&self, heads: &[Head]) -> Row {
        use sqlx::Row as _;
        let mut out = Vec::with_capacity(self.columns().len());
        for (i, head) in heads.iter().enumerate() {
            if is_null(self, i) {
                out.push((head.name.clone(), Value::Null));
                continue;
            }
            let v = match head.ty.as_str() {
                "BOOLEAN" => try_decode!(self, i, bool => Value::Bool),
                "TINYINT" => try_decode!(self, i, i8 => |v: i8| Value::Int(v.into())),
                "SMALLINT" => try_decode!(self, i, i16 => |v: i16| Value::Int(v.into())),
                "MEDIUMINT" | "INT" => try_decode!(self, i, i32 => |v: i32| Value::Int(v.into())),
                "BIGINT" => try_decode!(self, i, i64 => Value::Int),
                "TINYINT UNSIGNED" => try_decode!(self, i, u8 => |v: u8| Value::Int(v.into())),
                "SMALLINT UNSIGNED" => try_decode!(self, i, u16 => |v: u16| Value::Int(v.into())),
                "MEDIUMINT UNSIGNED" | "INT UNSIGNED" => try_decode!(self, i, u32 => |v: u32| Value::Int(v.into())),
                "BIGINT UNSIGNED" => try_decode!(self, i, u64 => |v: u64| i64::try_from(v).map(Value::Int).unwrap_or(Value::Text(v.to_string()))),
                "FLOAT" => try_decode!(self, i, f32 => |v: f32| Value::Float(v.into())),
                "DOUBLE" => try_decode!(self, i, f64 => Value::Float),
                "DECIMAL" => self.try_get_unchecked::<String, _>(i).ok().map(Value::Text),
                "JSON" => try_decode!(self, i, serde_json::Value => Value::Json),
                "DATETIME" => try_decode!(self, i, PrimitiveDateTime => naive_dt),
                "TIMESTAMP" => try_decode!(self, i, OffsetDateTime => rfc3339),
                "DATE" => try_decode!(self, i, Date => |v: Date| Value::Text(date_text(v))),
                "TIME" => try_decode!(self, i, Time => |v: Time| Value::Text(time_text(v)), sqlx::mysql::types::MySqlTime => long_time),
                "YEAR" => try_decode!(self, i, u16 => |v: u16| Value::Int(v.into())),
                // Text that is compared byte by byte, and so the JSON of MariaDB, is called
                // `BLOB` too: only real bytes are not a `String`.
                _ => None,
            }
            .or_else(|| try_decode!(self, i, String => Value::Text, Vec<u8> => Value::Bytes))
            .unwrap_or_else(|| unsupported(&head.name, &head.ty));
            out.push((head.name.clone(), v));
        }
        out
    }
}

fn log_query(log: bool, sql: &str, binds: &[Value], rows: usize, started: Instant) {
    let ms = started.elapsed().as_secs_f64() * 1000.0;
    if log && chyabrung_core::config::is_local() {
        tracing::debug!(target: "chyabrung::sql", sql, binds = ?binds, ms);
    } else if log {
        // Values can be password hashes, tokens or personal data.
        tracing::debug!(target: "chyabrung::sql", sql, binds = binds.len(), ms);
    }
    chyabrung_core::debug::record_query(|| {
        use std::hash::{Hash, Hasher};
        let mut values = std::collections::hash_map::DefaultHasher::new();
        format!("{binds:?}").hash(&mut values);
        chyabrung_core::debug::QueryRecord::new(sql, values.finish(), rows, ms)
    });
}

impl Executor {
    pub(crate) fn execute<'a>(&'a self, sql: &'a str, binds: &'a [Value], log: bool) -> Boxed<'a, Result<ExecResult>> {
        boxed(self.run_execute(sql, binds, log))
    }

    pub(crate) fn fetch<'a>(&'a self, sql: &'a str, binds: &'a [Value], log: bool) -> Boxed<'a, Result<Vec<Row>>> {
        boxed(self.run_fetch(sql, binds, log))
    }

    pub(crate) fn execute_script<'a>(&'a self, sql: &'a str) -> Boxed<'a, Result<()>> {
        boxed(self.run_script(sql))
    }

    async fn run_execute(&self, sql: &str, binds: &[Value], log: bool) -> Result<ExecResult> {
        let started = Instant::now();
        let r = on_executor!(self, e => {
            bind_all!(sqlx::query::<Driver>(sqlx::AssertSqlSafe(sql.to_owned())), binds).execute(e).await.map(NativeResult::into_exec).map_err(db_err)
        });
        log_query(log, sql, binds, r.as_ref().map_or(0, |r: &ExecResult| r.rows_affected as usize), started);
        r
    }

    async fn run_fetch(&self, sql: &str, binds: &[Value], log: bool) -> Result<Vec<Row>> {
        let started = Instant::now();
        let keep = !self.is_sqlite() || !sql.contains('*');
        let r = on_executor!(self, e => {
            bind_all!(sqlx::query::<Driver>(sqlx::AssertSqlSafe(sql.to_owned())), binds)
                .persistent(keep)
                .fetch_all(e)
                .await
                .map(|rows| convert_all(&rows))
                .map_err(db_err)
        });
        log_query(log, sql, binds, r.as_ref().map_or(0, Vec::len), started);
        r
    }

    /// A kept `SELECT *` of SQLite breaks when a migration removes a column.
    fn is_sqlite(&self) -> bool {
        #[cfg(feature = "sqlite")]
        return matches!(self, Executor::Sqlite(_) | Executor::SqliteTx(_));
        #[cfg(not(feature = "sqlite"))]
        false
    }

    async fn run_script(&self, sql: &str) -> Result<()> {
        on_executor!(self, e => {
            sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_owned())).execute(e).await.map(|_| ()).map_err(db_err)
        })
    }
}

/// Postgres column types per table (`udt_name`), used to cast bound parameters.
pub(crate) type ColumnTypes = HashMap<String, Arc<HashMap<String, String>>>;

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
    pub(crate) types: Arc<RwLock<ColumnTypes>>,
}

impl std::fmt::Debug for Db {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Db").field("dialect", &self.dialect).finish_non_exhaustive()
    }
}

/// Create the folder of a SQLite file (`sqlite://database/app.sqlite` → `database/`).
fn create_sqlite_dir(url: &str) {
    let path = url.trim_start_matches("sqlite://").trim_start_matches("sqlite:");
    let path = path.split('?').next().unwrap_or("");
    if let Some(dir) = std::path::Path::new(path).parent().filter(|d| !d.as_os_str().is_empty()) {
        let _ = std::fs::create_dir_all(dir);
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

macro_rules! pool_options {
    ($opts:ty, $o:expr, $memory:expr) => {{
        let o: &DbOptions = $o;
        let mut p = <$opts>::new()
            .max_connections(if $memory { 1 } else { o.max_connections })
            .min_connections(if $memory { 1 } else { o.min_connections })
            .acquire_timeout(o.acquire_timeout);
        if $memory {
            p = p.idle_timeout(None).max_lifetime(None);
        }
        p
    }};
}

/// SQLite connections remember the tables, and a `SELECT *` planned from an old
/// memory crashes the connection. Any read of the database refreshes it, so a
/// running app survives a migration made by another process.
#[cfg(feature = "sqlite")]
async fn see_new_columns(conn: &mut sqlx::SqliteConnection) -> sqlx::Result<bool> {
    let _ = sqlx::query("SELECT 1 FROM sqlite_master LIMIT 1").execute(conn).await;
    Ok(true)
}

/// Create the database of `url` when its server runs on this computer and does
/// not have it yet. Other connection problems are left for [`Db::connect`].
#[cfg(feature = "postgres")]
async fn create_local_pg_database(url: &str) -> Result<()> {
    use sqlx::{postgres::PgConnectOptions, ConnectOptions, Connection};
    if Dialect::from_url(url) != Some(Dialect::Postgres) {
        return Ok(());
    }
    let Ok(options) = url.parse::<PgConnectOptions>() else { return Ok(()) };
    if !matches!(options.get_host(), "localhost" | "127.0.0.1" | "::1" | "[::1]") {
        return Ok(());
    }
    let Some(name) = options.get_database().map(str::to_owned) else { return Ok(()) };
    match options.connect().await {
        Ok(conn) => {
            let _ = conn.close().await;
            return Ok(());
        }
        // 3D000: the database does not exist.
        Err(sqlx::Error::Database(e)) if e.code().as_deref() == Some("3D000") => {}
        Err(_) => return Ok(()),
    }
    create_pg_database(options, &name).await?;
    tracing::info!("created the database `{name}`");
    Ok(())
}

/// The name of a database, where a `.` is part of it.
#[cfg(any(feature = "postgres", feature = "mysql"))]
fn quoted(name: &str, quote: char) -> String {
    format!("{quote}{}{quote}", name.replace(quote, &format!("{quote}{quote}")))
}

#[cfg(any(feature = "postgres", feature = "mysql"))]
fn not_created(name: &str, e: sqlx::Error) -> Error {
    Error::unavailable(format!("Could not create the database `{name}`: {e}")).with_source(e)
}

#[cfg(feature = "postgres")]
async fn create_pg_database(options: sqlx::postgres::PgConnectOptions, name: &str) -> Result<()> {
    use sqlx::{ConnectOptions, Connection};
    // The server would cut it off, and two such names could become the same.
    if name.len() > 63 {
        return Err(Error::bad_request(format!("The database name `{name}` is too long: PostgreSQL allows 63 characters")));
    }
    let mut conn = options.database("postgres").connect().await.map_err(|e| not_created(name, e))?;
    let sql = format!("CREATE DATABASE {}", quoted(name, '"'));
    let created = sqlx::query(sqlx::AssertSqlSafe(sql)).execute(&mut conn).await;
    let _ = conn.close().await;
    created.map(|_| ()).map_err(|e| not_created(name, e))
}

/// The address of the server alone: `mysql://root@host/shop?x=1` → `mysql://root@host/?x=1`.
#[cfg(feature = "mysql")]
fn without_database(url: &str) -> String {
    let (address, query) = url.split_once('?').map_or((url, None), |(address, query)| (address, Some(query)));
    let host = address.find("://").map_or(0, |i| i + 3);
    let end = address[host..].find('/').map_or(address.len(), |i| host + i);
    format!("{}/{}", &address[..end], query.map(|q| format!("?{q}")).unwrap_or_default())
}

impl Db {
    /// Connect to a database URL (`postgres://`, `mysql://`, `sqlite://`).
    pub async fn connect(url: &str) -> Result<Db> {
        Self::connect_with(url, DbOptions::default()).await
    }

    fn with_exec(exec: Executor, dialect: Dialect, log: bool) -> Db {
        Db { exec, dialect, log, types: Arc::new(RwLock::new(HashMap::new())) }
    }

    /// Connect with custom pool options.
    pub async fn connect_with(url: &str, opts: DbOptions) -> Result<Db> {
        let dialect = Dialect::from_url(url).ok_or_else(|| {
            Error::internal(format!(
                "Unsupported database URL `{}`: expected postgres://, mysql:// or sqlite://",
                redact(url)
            ))
        })?;
        let memory = url.contains(":memory:");
        if dialect == Dialect::Sqlite && !memory {
            create_sqlite_dir(url);
        }
        let target = normalize_url(url, dialect);
        let fail = |e: sqlx::Error| {
            let hint = match dialect {
                Dialect::Sqlite => " (is the directory writable?)",
                Dialect::Postgres | Dialect::MySql => " (is the server running, and are the DB_* settings in .env right?)",
            };
            Error::unavailable(format!("Could not connect to {}: {e}{hint}", redact(url))).with_source(e)
        };
        let _ = (&opts, memory, &target, &fail);
        let exec = match dialect {
            #[cfg(feature = "sqlite")]
            Dialect::Sqlite => Executor::Sqlite(
                boxed(
                    pool_options!(sqlx::sqlite::SqlitePoolOptions, &opts, memory)
                        .before_acquire(|conn, _| Box::pin(see_new_columns(conn)))
                        .connect(&target),
                )
                .await
                .map_err(fail)?,
            ),
            #[cfg(feature = "postgres")]
            Dialect::Postgres => Executor::Pg(
                boxed(pool_options!(sqlx::postgres::PgPoolOptions, &opts, memory).connect(&target)).await.map_err(fail)?,
            ),
            #[cfg(feature = "mysql")]
            Dialect::MySql => Executor::MySql(
                boxed(pool_options!(sqlx::mysql::MySqlPoolOptions, &opts, memory).connect(&target)).await.map_err(fail)?,
            ),
            #[allow(unreachable_patterns)]
            other => {
                let feature = match other {
                    Dialect::Sqlite => "sqlite",
                    Dialect::Postgres => "postgres",
                    Dialect::MySql => "mysql",
                };
                return Err(Error::internal(format!(
                    "{other:?} support is not compiled in: enable the `{feature}` feature of chyabrung"
                )));
            }
        };
        Ok(Self::with_exec(exec, dialect, opts.log_queries))
    }

    /// Create the database of `url` on its server, unless it is there.
    /// Returns whether it was created. A SQLite file is made by connecting to it.
    pub async fn create_database(url: &str) -> Result<bool> {
        let invalid = |e: sqlx::Error| Error::internal(format!("The database URL is not valid: {e}"));
        let _ = &invalid;
        match Dialect::from_url(url) {
            #[cfg(feature = "postgres")]
            Some(Dialect::Postgres) => {
                use sqlx::{ConnectOptions, Connection};
                let options = url.parse::<sqlx::postgres::PgConnectOptions>().map_err(invalid)?;
                let name = options.get_database().unwrap_or_default().to_string();
                match options.connect().await {
                    Ok(conn) => {
                        let _ = conn.close().await;
                        Ok(false)
                    }
                    Err(sqlx::Error::Database(e)) if e.code().as_deref() == Some("3D000") => create_pg_database(options, &name).await.map(|()| true),
                    Err(e) => Err(not_created(&name, e)),
                }
            }
            #[cfg(feature = "mysql")]
            Some(Dialect::MySql) => {
                use sqlx::{ConnectOptions, Connection};
                let options = url.parse::<sqlx::mysql::MySqlConnectOptions>().map_err(invalid)?;
                let name = options.get_database().unwrap_or_default().to_string();
                match options.connect().await {
                    Ok(conn) => {
                        let _ = conn.close().await;
                        return Ok(false);
                    }
                    // 1049: unknown database. 1044: this user may not see it, or it is not there.
                    Err(sqlx::Error::Database(e)) if e.try_downcast_ref::<sqlx::mysql::MySqlDatabaseError>().is_some_and(|e| matches!(e.number(), 1049 | 1044)) => {}
                    Err(e) => return Err(not_created(&name, e)),
                }
                let server = without_database(url);
                let mut conn = server.parse::<sqlx::mysql::MySqlConnectOptions>().map_err(invalid)?.connect().await.map_err(|e| not_created(&name, e))?;
                let sql = format!("CREATE DATABASE {} CHARACTER SET utf8mb4", quoted(&name, '`'));
                let created = sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(&mut conn).await;
                let _ = conn.close().await;
                created.map(|_| true).map_err(|e| not_created(&name, e))
            }
            Some(Dialect::Sqlite) => {
                let path = url.trim_start_matches("sqlite://").trim_start_matches("sqlite:");
                let path = path.split('?').next().unwrap_or("");
                let there = std::path::Path::new(path).exists();
                Self::connect(url).await?.close().await;
                Ok(!there)
            }
            // Says which driver is missing, or what is wrong with the URL.
            #[allow(unreachable_patterns)]
            _ => Self::connect(url).await.map(|_| false),
        }
    }

    /// Connect using the database settings in `.env`: `DATABASE_URL`, or
    /// `DB_CONNECTION` with `DB_HOST`, `DB_PORT`, `DB_DATABASE`,
    /// `DB_USERNAME` and `DB_PASSWORD` (see [`chyabrung_core::config::database_url`]).
    ///
    /// Never fails: if the variable is missing or the connection fails, the
    /// error is logged and every query returns a `503` explaining why. Use
    /// [`Db::try_connect_env`] to handle the error at startup.
    pub async fn connect_env() -> Db {
        let db = match Self::try_connect_env().await {
            Ok(db) => db,
            Err(e) => {
                tracing::error!("{}", e.message());
                Db::disconnected(e.message())
            }
        };
        Self::set_global_if_unset(&db);
        db
    }

    /// Connect using the database settings in `.env`, returning errors.
    ///
    /// The first database connected this way also becomes the
    /// [global default](Db::current), so models work without `&db`.
    ///
    /// In development, a PostgreSQL database that does not exist yet on this
    /// computer is created.
    pub async fn try_connect_env() -> Result<Db> {
        let url = chyabrung_core::config::database_url().map_err(Error::internal)?;
        #[cfg(feature = "postgres")]
        if *chyabrung_core::config::environment() == chyabrung_core::config::Environment::Development {
            create_local_pg_database(&url).await?;
        }
        let db = Self::connect(&url).await?;
        Self::set_global_if_unset(&db);
        Ok(db)
    }

    /// The database models use when no `&db` is given (`Post::find(id)`,
    /// `post.save()`), looked up in this order:
    ///
    /// 1. the database of an enclosing [`Db::scope`] (and inside
    ///    [`Db::transaction`], the transaction);
    /// 2. the `Db` registered with `App::state(db)` on the app handling the
    ///    current request;
    /// 3. the global default: the first [`Db::connect_env`] connection, or
    ///    one set with [`Db::set_global`].
    pub fn current() -> Result<Db> {
        if let Some(db) = scoped_db() {
            return Ok(db);
        }
        if let Some(db) = chyabrung_core::extract::current_state::<Db>() {
            return Ok(db);
        }
        let global = GLOBAL_DB.read().unwrap_or_else(|e| e.into_inner());
        global.clone().ok_or_else(|| {
            Error::internal(
                "No database for this model call: register it with `App::new().state(db)`, connect with `Db::connect_env()`, or pass one explicitly (`Post::on(&db)`, `post.save_on(&db)`)",
            )
        })
    }

    /// Make `db` the global default (see [`Db::current`]).
    pub fn set_global(db: Db) {
        *GLOBAL_DB.write().unwrap_or_else(|e| e.into_inner()) = Some(db);
        Self::register_health_check();
    }

    /// Report the global database in the app's health check.
    fn register_health_check() {
        chyabrung_core::health::register("database", || async {
            let db = GLOBAL_DB.read().unwrap_or_else(|e| e.into_inner()).clone();
            match db {
                Some(db) => db.execute("SELECT 1", Vec::<crate::Value>::new()).await.map(|_| ()),
                None => Ok(()),
            }
        });
    }

    fn set_global_if_unset(db: &Db) {
        let mut g = GLOBAL_DB.write().unwrap_or_else(|e| e.into_inner());
        if g.is_none() {
            *g = Some(db.clone());
            Self::register_health_check();
        }
    }

    /// Run `fut` with this database as the [current](Db::current) one, so
    /// model calls inside it use it. Handy in tests and background tasks:
    ///
    /// ```no_run
    /// # use chyabrung_db::Db;
    /// # async fn run(db: Db) {
    /// db.scope(async {
    ///     // Post::create(&json!({...})).await?; uses `db`
    /// }).await;
    /// # }
    /// ```
    pub async fn scope<F: Future>(&self, fut: F) -> F::Output {
        // What starts in here keeps using this database: a task, a stream, a WebSocket.
        static CARRIED: std::sync::Once = std::sync::Once::new();
        CARRIED.call_once(|| {
            chyabrung_core::task::carry(|| {
                let db = scoped_db()?;
                Some(Arc::new(move |fut| Box::pin(SCOPED_DB.scope(Some(db.clone()), fut)) as _))
            })
        });
        SCOPED_DB.scope(Some(self.clone()), fut).await
    }

    /// Run `fut` with the database of the app, also inside [`scope`](Db::scope).
    #[doc(hidden)]
    pub async fn unscoped<F: Future>(fut: F) -> F::Output {
        SCOPED_DB.scope(None, fut).await
    }

    /// A fresh in-memory SQLite database (great for tests).
    pub async fn memory() -> Result<Db> {
        Self::connect("sqlite::memory:").await
    }

    /// A handle whose queries all fail with `reason`.
    pub fn disconnected(reason: impl Into<String>) -> Db {
        let reason: String = reason.into();
        Self::with_exec(Executor::Disconnected(reason.into()), Dialect::Sqlite, false)
    }

    /// Whether this handle has a live pool.
    pub fn is_connected(&self) -> bool {
        !matches!(self.exec, Executor::Disconnected(_))
    }

    /// The SQL dialect.
    pub fn dialect(&self) -> Dialect {
        self.dialect
    }

    /// The native SQLite pool (for SQLx queries the builder can't express).
    #[cfg(feature = "sqlite")]
    pub fn sqlite_pool(&self) -> Option<&sqlx::SqlitePool> {
        match &self.exec {
            Executor::Sqlite(p) => Some(p),
            _ => None,
        }
    }

    /// The native PostgreSQL pool.
    #[cfg(feature = "postgres")]
    pub fn pg_pool(&self) -> Option<&sqlx::PgPool> {
        match &self.exec {
            Executor::Pg(p) => Some(p),
            _ => None,
        }
    }

    /// The native MySQL pool.
    #[cfg(feature = "mysql")]
    pub fn mysql_pool(&self) -> Option<&sqlx::MySqlPool> {
        match &self.exec {
            Executor::MySql(p) => Some(p),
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
        Ok(self.exec.execute(&sql, &binds, self.log).await?.rows_affected)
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

    /// Column types of `tables` (Postgres only; cached). Used to cast bound
    /// parameters so text values work for `TIMESTAMPTZ`, `UUID`, `JSONB`...
    /// A table can have an alias (`users as u`) and a schema (`crm.users`);
    /// its types are found under every name a query can use for it.
    pub(crate) async fn column_types(&self, tables: &[String]) -> Result<Option<Arc<ColumnTypes>>> {
        if self.dialect != Dialect::Postgres {
            return Ok(None);
        }
        let mut found = ColumnTypes::new();
        for table in tables {
            let name = table.split_whitespace().next().unwrap_or(table);
            let types = self.types_of(name).await?;
            let bare = name.rsplit('.').next().unwrap_or(name);
            for known_as in [name, bare, table.split_whitespace().last().unwrap_or(name)] {
                found.entry(known_as.to_string()).or_insert_with(|| types.clone());
            }
        }
        Ok(Some(Arc::new(found)))
    }

    async fn types_of(&self, table: &str) -> Result<Arc<HashMap<String, String>>> {
        #[derive(serde::Deserialize)]
        struct Col {
            column_name: String,
            udt_name: String,
        }
        if let Some(types) = self.types.read().unwrap_or_else(|p| p.into_inner()).get(table) {
            return Ok(types.clone());
        }
        let (schema, name) = match table.rsplit_once('.') {
            Some((schema, name)) => (Value::Text(schema.into()), name),
            None => (Value::Null, table),
        };
        let rows = self
            .exec
            .fetch(
                "SELECT column_name::text AS column_name, udt_name::text AS udt_name FROM information_schema.columns \
                 WHERE table_name = $1 AND ($2::text IS NULL AND table_schema = ANY(current_schemas(false)) OR table_schema = $2::text)",
                &[Value::Text(name.into()), schema],
                false,
            )
            .await?;
        let types: HashMap<_, _> = rows.into_iter().filter_map(|r| from_row::<Col>(r).ok()).map(|c| (c.column_name, c.udt_name)).collect();
        let types = Arc::new(types);
        // A migration may still create a table that is missing now.
        if !types.is_empty() {
            self.types.write().unwrap_or_else(|p| p.into_inner()).insert(table.to_string(), types.clone());
        }
        Ok(types)
    }

    /// Whether `table` has this column.
    #[doc(hidden)]
    pub async fn has_column(&self, table: &str, column: &str) -> Result<bool> {
        let known = self.types.read().unwrap_or_else(|p| p.into_inner()).get(table).cloned();
        let types = match (known, self.dialect) {
            (Some(types), _) => types,
            (None, Dialect::Postgres) => self.types_of(table).await?,
            (None, dialect) => {
                let (schema, name) = table.rsplit_once('.').map_or((None, table), |(schema, name)| (Some(schema), name));
                let names: Vec<String> = match dialect {
                    Dialect::Sqlite => self.select("SELECT name FROM pragma_table_info(?)", [name]).await?,
                    _ => {
                        let sql = "SELECT COLUMN_NAME AS name FROM information_schema.COLUMNS WHERE TABLE_NAME = ? AND TABLE_SCHEMA = COALESCE(?, DATABASE())";
                        self.select(sql, [Value::from(name), schema.map_or(Value::Null, Value::from)]).await?
                    }
                };
                let types = Arc::new(names.into_iter().map(|name| (name, String::new())).collect::<HashMap<_, _>>());
                if !types.is_empty() {
                    self.types.write().unwrap_or_else(|p| p.into_inner()).insert(table.to_string(), types.clone());
                }
                types
            }
        };
        Ok(types.keys().any(|name| name.eq_ignore_ascii_case(column)))
    }

    /// A query on a table known by its name only: the rows of the current
    /// tenant when the table has a `tenant_id`.
    #[doc(hidden)]
    pub async fn tenant_table(&self, table: &str) -> Result<QueryBuilder> {
        let query = self.table(table);
        match crate::tenant::of(&[crate::tenant::COLUMN]) {
            Some(id) if self.has_column(table, crate::tenant::COLUMN).await? => Ok(query.scoped_to(crate::tenant::COLUMN, id)),
            _ => Ok(query),
        }
    }

    /// Forget cached column types (after migrations change tables).
    pub fn clear_schema_cache(&self) {
        if let Ok(mut c) = self.types.write() {
            c.clear();
        }
    }

    /// Begin a transaction, or one inside the open transaction. Call
    /// [`Tx::commit`] or [`Tx::rollback`]; dropping it without committing
    /// rolls back.
    pub async fn begin(&self) -> Result<Tx> {
        let exec = match &self.exec {
            #[cfg(feature = "sqlite")]
            Executor::Sqlite(p) => {
                // Without IMMEDIATE, two transactions that read before they write fail with "database is locked".
                Executor::SqliteTx(Slot::new(boxed(p.begin_with("BEGIN IMMEDIATE")).await.map_err(db_err)?))
            }
            #[cfg(feature = "postgres")]
            Executor::Pg(p) => Executor::PgTx(Slot::new(boxed(p.begin()).await.map_err(db_err)?)),
            #[cfg(feature = "mysql")]
            Executor::MySql(p) => Executor::MySqlTx(Slot::new(boxed(p.begin()).await.map_err(db_err)?)),
            Executor::Disconnected(why) => return Err(not_connected(why)),
            #[allow(unreachable_patterns)]
            _ => return self.begin_inside().await,
        };
        Ok(Tx { db: Db { exec, dialect: self.dialect, log: self.log, types: self.types.clone() }, savepoint: None })
    }

    async fn begin_inside(&self) -> Result<Tx> {
        let next = |s: &mut Savepoints| {
            s.last += 1;
            s.last
        };
        let id = self.exec.savepoints(next).ok_or_else(tx_done)?;
        self.exec.execute_script(&format!("SAVEPOINT chy_{id}")).await?;
        self.exec.savepoints(|s| s.open.push(id));
        Ok(Tx { db: self.clone(), savepoint: Some(id) })
    }

    /// Run `f` in a transaction: commit on `Ok`, roll back on `Err`.
    ///
    /// Inside another transaction, an `Err` undoes only what `f` did, and the
    /// outer one decides about the rest. Run such inner transactions one after
    /// the other, not at the same time: they share one connection.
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
        // Model calls without `&db` inside the closure use the transaction.
        match SCOPED_DB.scope(Some(tx.db.clone()), f(tx.db.clone())).await {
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
        match &self.exec {
            #[cfg(feature = "sqlite")]
            Executor::Sqlite(p) => p.close().await,
            #[cfg(feature = "postgres")]
            Executor::Pg(p) => p.close().await,
            #[cfg(feature = "mysql")]
            Executor::MySql(p) => p.close().await,
            _ => {}
        }
    }
}

/// An open transaction. Use [`Tx::db`] (or deref) to run queries in it.
pub struct Tx {
    db: Db,
    /// Set when it is inside another transaction.
    savepoint: Option<u64>,
}

impl Drop for Tx {
    fn drop(&mut self) {
        if let Some(id) = self.savepoint {
            self.db.exec.savepoints(|s| {
                if s.close(id) {
                    s.dropped.push(id);
                }
            });
        }
    }
}

impl Executor {
    fn savepoints<T>(&self, f: impl FnOnce(&mut Savepoints) -> T) -> Option<T> {
        let inner: &std::sync::Mutex<Savepoints> = match self {
            #[cfg(feature = "sqlite")]
            Executor::SqliteTx(slot) => &slot.inner,
            #[cfg(feature = "postgres")]
            Executor::PgTx(slot) => &slot.inner,
            #[cfg(feature = "mysql")]
            Executor::MySqlTx(slot) => &slot.inner,
            _ => return None,
        };
        Some(f(&mut inner.lock().unwrap_or_else(|e| e.into_inner())))
    }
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

macro_rules! finish_tx {
    ($self:expr, $method:ident) => {
        match &$self.db.exec {
            #[cfg(feature = "sqlite")]
            Executor::SqliteTx(slot) => {
                let mut tx = slot.tx.lock().await.take().ok_or_else(tx_done)?;
                undo_dropped!(slot, &mut tx);
                boxed(tx.$method()).await.map_err(db_err)
            }
            #[cfg(feature = "postgres")]
            Executor::PgTx(slot) => {
                let mut tx = slot.tx.lock().await.take().ok_or_else(tx_done)?;
                undo_dropped!(slot, &mut tx);
                boxed(tx.$method()).await.map_err(db_err)
            }
            #[cfg(feature = "mysql")]
            Executor::MySqlTx(slot) => {
                let mut tx = slot.tx.lock().await.take().ok_or_else(tx_done)?;
                undo_dropped!(slot, &mut tx);
                boxed(tx.$method()).await.map_err(db_err)
            }
            _ => Err(Error::internal("Not a transaction")),
        }
    };
}

impl Tx {
    /// A `Db` handle bound to this transaction.
    pub fn db(&self) -> Db {
        self.db.clone()
    }

    /// Commit.
    pub async fn commit(self) -> Result<()> {
        match self.savepoint {
            Some(id) => self.end_inside(id, &["RELEASE SAVEPOINT"]).await,
            None => match self.lost().await? {
                Some(failed) => {
                    let _: Result<()> = async { finish_tx!(self, rollback) }.await;
                    Err(failed.error())
                }
                None => finish_tx!(self, commit),
            },
        }
    }

    /// The failure that makes the database save nothing, though a commit would report no error.
    async fn lost(&self) -> Result<Option<Failed>> {
        match &self.db.exec {
            #[cfg(feature = "postgres")]
            Executor::PgTx(slot) => {
                let Some(failed) = slot.failed() else { return Ok(None) };
                let mut tx = slot.tx.lock().await;
                let t = tx.as_mut().ok_or_else(tx_done)?;
                undo_dropped!(slot, t);
                // Going back to a savepoint made the transaction work again.
                let works = sqlx::raw_sql("SELECT 1").execute(&mut **t).await.is_ok();
                Ok((!works).then_some(failed))
            }
            #[cfg(feature = "mysql")]
            Executor::MySqlTx(slot) => Ok(slot.failed().filter(|failed| failed.ended)),
            _ => Ok(None),
        }
    }

    /// Roll back.
    pub async fn rollback(self) -> Result<()> {
        match self.savepoint {
            Some(id) => self.end_inside(id, &["ROLLBACK TO SAVEPOINT", "RELEASE SAVEPOINT"]).await,
            None => finish_tx!(self, rollback),
        }
    }

    async fn end_inside(&self, id: u64, commands: &[&str]) -> Result<()> {
        let exec = &self.db.exec;
        if !exec.savepoints(|s| s.open.contains(&id)).unwrap_or(false) {
            return Err(tx_done());
        }
        for command in commands {
            exec.execute_script(&format!("{command} chy_{id}")).await?;
        }
        exec.savepoints(|s| s.close(id));
        Ok(())
    }
}

pub(crate) fn row_err<T>(e: crate::de::RowError) -> Error {
    let hint = if e.to_string().contains("missing field `") {
        ". Select that column too; if JSON leaves it out, write `#[serde(skip_serializing, default)]` on the field"
    } else {
        ""
    };
    Error::internal(format!("Failed to map database row to `{}`: {e}{hint}", std::any::type_name::<T>()))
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
    fn a_missing_field_says_what_to_do() {
        use serde::de::Error as _;
        let missing = row_err::<String>(crate::de::RowError::missing_field("password")).to_string();
        assert!(missing.contains("missing field `password`") && missing.contains("skip_serializing, default"), "{missing}");
        let other = row_err::<String>(crate::de::RowError::custom("invalid number")).to_string();
        assert!(!other.contains("skip_serializing"), "{other}");
    }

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
