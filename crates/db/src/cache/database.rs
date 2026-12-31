use super::{env, expires_at, not_a_number, now_ms, CacheDriver, CacheStore, LOG};
use crate::{Db, Dialect, Schema, Value};
use chyabrung_core::{Error, Result};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::OnceCell;

const HOUR_MS: i64 = 60 * 60 * 1000;

/// A cache store in database tables: values in `cache`, locks in
/// `cache_locks`. Make the tables with a migration holding
/// `chyabrung::db::cache::tables!();`.
///
/// ```no_run
/// # use chyabrung_db::cache::DatabaseStore;
/// # use chyabrung_db::CacheStore;
/// let reports: CacheStore = DatabaseStore::new()
///     .connection("sqlite://database/reports.sqlite")
///     .table("report_cache")
///     .into();
/// ```
///
/// By default it uses the app's [current database](Db::current), so inside
/// [`Db::transaction`] cache writes roll back with the transaction. Give
/// it its own [`connection`](DatabaseStore::connection) to avoid that.
#[derive(Clone, Debug)]
pub struct DatabaseStore {
    values: Source,
    table: String,
    locks: Option<Source>,
    lock_table: String,
}

#[derive(Clone)]
enum Source {
    Current,
    Fixed(Db),
    Url(String, Arc<OnceCell<Db>>),
}

impl std::fmt::Debug for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Source::Current => f.write_str("current database"),
            Source::Fixed(_) => f.write_str("given database"),
            Source::Url(..) => f.write_str("own connection"),
        }
    }
}

impl Source {
    fn url(url: String) -> Self {
        Source::Url(url, Arc::default())
    }

    async fn db(&self) -> Result<Db> {
        match self {
            Source::Current => Db::current(),
            Source::Fixed(db) => Ok(db.clone()),
            Source::Url(url, cell) => cell.get_or_try_init(|| Db::connect(url)).await.cloned(),
        }
    }
}

fn table_name() -> String {
    env("DB_CACHE_TABLE").unwrap_or_else(|| "cache".into())
}

fn lock_table_name() -> String {
    env("DB_CACHE_LOCK_TABLE").unwrap_or_else(|| "cache_locks".into())
}

impl Default for DatabaseStore {
    fn default() -> Self {
        Self::new()
    }
}

impl DatabaseStore {
    /// The store described by `.env`: `DB_CACHE_CONNECTION` (a database URL;
    /// default: the app's database), `DB_CACHE_TABLE` (default `cache`),
    /// `DB_CACHE_LOCK_CONNECTION` (default: the same as the values) and
    /// `DB_CACHE_LOCK_TABLE` (default `cache_locks`).
    pub fn new() -> Self {
        chyabrung_core::config::load_dotenv();
        Self {
            values: env("DB_CACHE_CONNECTION").map_or(Source::Current, Source::url),
            table: table_name(),
            locks: env("DB_CACHE_LOCK_CONNECTION").map(Source::url),
            lock_table: lock_table_name(),
        }
    }

    /// Keep values in the database at `url` instead of the app's.
    pub fn connection(mut self, url: &str) -> Self {
        self.values = Source::url(url.to_string());
        self
    }

    /// Keep values in this database.
    pub fn on(mut self, db: &Db) -> Self {
        self.values = Source::Fixed(db.clone());
        self
    }

    /// The table for values.
    pub fn table(mut self, table: &str) -> Self {
        self.table = table.to_string();
        self
    }

    /// Keep locks in the database at `url`.
    pub fn lock_connection(mut self, url: &str) -> Self {
        self.locks = Some(Source::url(url.to_string()));
        self
    }

    /// Keep locks in this database.
    pub fn lock_on(mut self, db: &Db) -> Self {
        self.locks = Some(Source::Fixed(db.clone()));
        self
    }

    /// The table for locks.
    pub fn lock_table(mut self, table: &str) -> Self {
        self.lock_table = table.to_string();
        self
    }
}

impl From<DatabaseStore> for CacheStore {
    fn from(store: DatabaseStore) -> Self {
        let locks = store.locks.unwrap_or_else(|| store.values.clone());
        CacheStore::custom(DatabaseDriver {
            values: store.values,
            table: store.table,
            locks,
            lock_table: store.lock_table,
            last_prune: AtomicI64::new(now_ms()),
        })
    }
}

/// The statements that make the cache tables (named by `DB_CACHE_TABLE`
/// and `DB_CACHE_LOCK_TABLE`, default `cache` and `cache_locks`).
pub fn create_tables(schema: &mut Schema) {
    let text = if schema.dialect() == Dialect::MySql { "LONGTEXT" } else { "TEXT" };
    let (values, locks) = (table_name(), lock_table_name());
    schema.raw(format!(
        "CREATE TABLE {values} (cache_key VARCHAR(255) NOT NULL PRIMARY KEY, value {text} NOT NULL, expires_at BIGINT NOT NULL)"
    ));
    schema.raw(format!("CREATE INDEX {values}_expires_at_index ON {values} (expires_at)"));
    schema.raw(format!(
        "CREATE TABLE {locks} (lock_key VARCHAR(255) NOT NULL PRIMARY KEY, owner VARCHAR(255) NOT NULL, expires_at BIGINT NOT NULL)"
    ));
    schema.raw(format!("CREATE INDEX {locks}_expires_at_index ON {locks} (expires_at)"));
}

/// The statements that drop the cache tables.
pub fn drop_tables(schema: &mut Schema) {
    schema.drop_if_exists(&lock_table_name());
    schema.drop_if_exists(&table_name());
}

struct DatabaseDriver {
    values: Source,
    table: String,
    locks: Source,
    lock_table: String,
    last_prune: AtomicI64,
}

#[derive(serde::Deserialize)]
struct Row {
    value: String,
    expires_at: i64,
}

#[derive(serde::Deserialize)]
struct LockRow {
    owner: String,
    expires_at: i64,
}

fn stamp(ttl: Option<Duration>) -> Value {
    Value::Int(expires_at(ttl).unwrap_or(0))
}

fn check_name(table: &str) -> Result<()> {
    if table.is_empty() || !table.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(Error::internal(format!("The cache table name `{table}` is not valid; use letters, digits and _")));
    }
    Ok(())
}

fn explain(table: &str, e: Error) -> Error {
    let m = e.message();
    if m.contains(table) && ["no such table", "does not exist", "doesn't exist"].iter().any(|s| m.contains(s)) {
        return Error::internal(format!(
            "The cache table `{table}` doesn't exist yet. Make it with `chy make:migration create_cache_table`, then run `chy db:migrate`"
        ));
    }
    e
}

fn insert_ignore(dialect: Dialect, table: &str, columns: &str) -> String {
    match dialect {
        Dialect::MySql => format!("INSERT IGNORE INTO {table} ({columns}) VALUES (?, ?, ?)"),
        _ => format!("INSERT INTO {table} ({columns}) VALUES (?, ?, ?) ON CONFLICT DO NOTHING"),
    }
}

impl DatabaseDriver {
    async fn values_db(&self) -> Result<Db> {
        check_name(&self.table)?;
        self.values.db().await
    }

    async fn locks_db(&self) -> Result<Db> {
        check_name(&self.lock_table)?;
        self.locks.db().await
    }

    async fn insert_new(&self, db: &Db, key: &str, value: &str, expires: i64) -> Result<bool> {
        let t = &self.table;
        db.execute(
            &format!("DELETE FROM {t} WHERE cache_key = ? AND expires_at <> 0 AND expires_at <= ?"),
            [Value::from(key), Value::Int(now_ms())],
        )
        .await?;
        let sql = insert_ignore(db.dialect(), t, "cache_key, value, expires_at");
        Ok(db.execute(&sql, [Value::from(key), Value::from(value), Value::Int(expires)]).await? == 1)
    }

    async fn prune_hourly(&self) {
        let now = now_ms();
        let last = self.last_prune.load(Ordering::Relaxed);
        if now - last < HOUR_MS || self.last_prune.compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed).is_err() {
            return;
        }
        if let Err(e) = self.prune().await {
            tracing::warn!(target: LOG, "removing expired cache rows failed: {}", e.message());
        }
    }

    async fn get_row(&self, db: &Db, key: &str) -> Result<Option<Row>> {
        let t = &self.table;
        let row: Option<Row> = db
            .select_one(&format!("SELECT value, expires_at FROM {t} WHERE cache_key = ?"), [Value::from(key)])
            .await
            .map_err(|e| explain(t, e))?;
        Ok(row.filter(|r| r.expires_at == 0 || r.expires_at > now_ms()))
    }
}

#[async_trait::async_trait]
impl CacheDriver for DatabaseDriver {
    async fn get(&self, key: &str) -> Result<Option<String>> {
        let db = self.values_db().await?;
        Ok(self.get_row(&db, key).await?.map(|r| r.value))
    }

    async fn put(&self, key: &str, value: String, ttl: Option<Duration>) -> Result<()> {
        let db = self.values_db().await?;
        let t = &self.table;
        let sql = match db.dialect() {
            Dialect::MySql => format!(
                "INSERT INTO {t} (cache_key, value, expires_at) VALUES (?, ?, ?) ON DUPLICATE KEY UPDATE value = VALUES(value), expires_at = VALUES(expires_at)"
            ),
            _ => format!(
                "INSERT INTO {t} (cache_key, value, expires_at) VALUES (?, ?, ?) ON CONFLICT (cache_key) DO UPDATE SET value = excluded.value, expires_at = excluded.expires_at"
            ),
        };
        db.execute(&sql, [Value::from(key), Value::from(value), stamp(ttl)]).await.map_err(|e| explain(t, e))?;
        self.prune_hourly().await;
        Ok(())
    }

    async fn add(&self, key: &str, value: String, ttl: Option<Duration>) -> Result<bool> {
        let db = self.values_db().await?;
        let added = self.insert_new(&db, key, &value, expires_at(ttl).unwrap_or(0)).await.map_err(|e| explain(&self.table, e))?;
        self.prune_hourly().await;
        Ok(added)
    }

    async fn increment(&self, key: &str, by: i64) -> Result<Option<i64>> {
        let db = self.values_db().await?;
        let t = &self.table;
        for _ in 0..20 {
            let Some(row) = self.get_row(&db, key).await? else { return Ok(None) };
            let current = row.value.trim().parse::<i64>().map_err(|_| not_a_number(key))?;
            let next = current.saturating_add(by);
            if next == current {
                return Ok(Some(current));
            }
            if current.checked_add(by).is_some() {
                return add_in_one_step(&db, t, key, by).await;
            }
            let swapped = db
                .execute(
                    &format!("UPDATE {t} SET value = ? WHERE cache_key = ? AND value = ? AND expires_at = ?"),
                    [Value::from(next.to_string()), Value::from(key), Value::from(row.value), Value::Int(row.expires_at)],
                )
                .await?;
            if swapped == 1 {
                return Ok(Some(next));
            }
        }
        Err(Error::unavailable(format!("The counter `{key}` is changing too fast to update; try again")))
    }

    async fn touch(&self, key: &str, ttl: Duration) -> Result<bool> {
        let db = self.values_db().await?;
        let t = &self.table;
        let changed = db
            .execute(
                &format!("UPDATE {t} SET expires_at = ? WHERE cache_key = ? AND (expires_at = 0 OR expires_at > ?)"),
                [stamp(Some(ttl)), Value::from(key), Value::Int(now_ms())],
            )
            .await
            .map_err(|e| explain(t, e))?;
        Ok(changed > 0)
    }

    async fn forget(&self, key: &str) -> Result<bool> {
        let db = self.values_db().await?;
        let t = &self.table;
        Ok(db.execute(&format!("DELETE FROM {t} WHERE cache_key = ?"), [Value::from(key)]).await.map_err(|e| explain(t, e))? > 0)
    }

    async fn flush(&self) -> Result<()> {
        let db = self.values_db().await?;
        let t = &self.table;
        db.execute(&format!("DELETE FROM {t}"), Vec::<Value>::new()).await.map_err(|e| explain(t, e)).map(|_| ())
    }

    async fn compare_and_swap(&self, key: &str, expected: Option<&str>, value: String, ttl: Option<Duration>) -> Result<bool> {
        let db = self.values_db().await?;
        let t = &self.table;
        let Some(expected) = expected else {
            return self.insert_new(&db, key, &value, expires_at(ttl).unwrap_or(0)).await.map_err(|e| explain(t, e));
        };
        let swapped = db
            .execute(
                &format!("UPDATE {t} SET value = ?, expires_at = ? WHERE cache_key = ? AND value = ? AND (expires_at = 0 OR expires_at > ?)"),
                [Value::from(value), stamp(ttl), Value::from(key), Value::from(expected), Value::Int(now_ms())],
            )
            .await
            .map_err(|e| explain(t, e))?;
        Ok(swapped == 1)
    }

    async fn acquire_lock(&self, name: &str, owner: &str, ttl: Option<Duration>) -> Result<bool> {
        let db = self.locks_db().await?;
        let t = &self.lock_table;
        db.execute(
            &format!("DELETE FROM {t} WHERE lock_key = ? AND expires_at <> 0 AND expires_at <= ?"),
            [Value::from(name), Value::Int(now_ms())],
        )
        .await
        .map_err(|e| explain(t, e))?;
        let sql = insert_ignore(db.dialect(), t, "lock_key, owner, expires_at");
        Ok(db.execute(&sql, [Value::from(name), Value::from(owner), stamp(ttl)]).await? == 1)
    }

    async fn release_lock(&self, name: &str, owner: &str) -> Result<bool> {
        let db = self.locks_db().await?;
        let t = &self.lock_table;
        let removed = db
            .execute(
                &format!("DELETE FROM {t} WHERE lock_key = ? AND owner = ? AND (expires_at = 0 OR expires_at > ?)"),
                [Value::from(name), Value::from(owner), Value::Int(now_ms())],
            )
            .await
            .map_err(|e| explain(t, e))?;
        Ok(removed > 0)
    }

    async fn force_release_lock(&self, name: &str) -> Result<()> {
        let db = self.locks_db().await?;
        let t = &self.lock_table;
        db.execute(&format!("DELETE FROM {t} WHERE lock_key = ?"), [Value::from(name)]).await.map_err(|e| explain(t, e)).map(|_| ())
    }

    async fn refresh_lock(&self, name: &str, owner: &str, ttl: Duration) -> Result<bool> {
        let db = self.locks_db().await?;
        let t = &self.lock_table;
        let changed = db
            .execute(
                &format!("UPDATE {t} SET expires_at = ? WHERE lock_key = ? AND owner = ? AND (expires_at = 0 OR expires_at > ?)"),
                [stamp(Some(ttl)), Value::from(name), Value::from(owner), Value::Int(now_ms())],
            )
            .await
            .map_err(|e| explain(t, e))?;
        Ok(changed > 0)
    }

    async fn lock_owner(&self, name: &str) -> Result<Option<String>> {
        let db = self.locks_db().await?;
        let t = &self.lock_table;
        let row: Option<LockRow> = db
            .select_one(&format!("SELECT owner, expires_at FROM {t} WHERE lock_key = ?"), [Value::from(name)])
            .await
            .map_err(|e| explain(t, e))?;
        Ok(row.filter(|r| r.expires_at == 0 || r.expires_at > now_ms()).map(|r| r.owner))
    }

    async fn prune(&self) -> Result<()> {
        let now = Value::Int(now_ms());
        let db = self.values_db().await?;
        let t = &self.table;
        db.execute(&format!("DELETE FROM {t} WHERE expires_at <> 0 AND expires_at <= ?"), [now.clone()])
            .await
            .map_err(|e| explain(t, e))?;
        let db = self.locks_db().await?;
        let t = &self.lock_table;
        db.execute(&format!("DELETE FROM {t} WHERE expires_at <> 0 AND expires_at <= ?"), [now]).await.map_err(|e| explain(t, e))?;
        Ok(())
    }
}
/// Let the database add, so counting at the same moment loses nothing.
/// `None` if the counter has expired meanwhile.
async fn add_in_one_step(db: &Db, table: &str, key: &str, by: i64) -> Result<Option<i64>> {
    let binds = [Value::Int(by), Value::from(key), Value::Int(now_ms())];
    let live = "WHERE cache_key = ? AND (expires_at = 0 OR expires_at > ?)";
    if db.dialect() == Dialect::MySql {
        // `LAST_INSERT_ID(x)` hands the new number back with the update.
        let sql = format!("UPDATE {table} SET value = LAST_INSERT_ID(CAST(value AS SIGNED) + ?) {live}");
        let done = db.exec.execute(&sql, &binds, db.log).await?;
        return Ok((done.rows_affected > 0).then(|| done.last_insert_id.unwrap_or(0)));
    }
    let sql = format!("UPDATE {table} SET value = CAST(CAST(value AS BIGINT) + CAST(? AS BIGINT) AS TEXT) {live} RETURNING value");
    let new: Vec<String> = db.select(&sql, binds).await?;
    Ok(new.first().and_then(|v| v.parse().ok()))
}

