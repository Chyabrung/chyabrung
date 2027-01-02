//! Migrations: `migrations/<timestamp>_<name>.rs` files, each with an `up`
//! and a `down` function using the [`Schema`] builder:
//!
//! ```ignore
//! use chyabrung::db::Schema;
//!
//! pub fn up(schema: &mut Schema) {
//!     schema.create("posts", |table| {
//!         table.id();
//!         table.string("title");
//!         table.timestamps();
//!     });
//! }
//!
//! pub fn down(schema: &mut Schema) {
//!     schema.drop_if_exists("posts");
//! }
//! ```
//!
//! `chyabrung::db::migrations!()` collects the folder into a [`Migrator`].
//! Migrations run in name order; each `run` is a *batch*, and `rollback`
//! undoes the last batch.

use crate::db::Db;
use crate::dialect::Dialect;
use crate::schema::{Schema, Step};
use chyabrung_core::{Error, Result};
use std::sync::Arc;

/// One migration: a name and its `up` / `down` functions.
struct Entry {
    name: String,
    up: fn(&mut Schema),
    down: fn(&mut Schema),
}

/// Status of one migration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationStatus {
    /// Migration name.
    pub name: String,
    /// Batch number if applied.
    pub batch: Option<i64>,
}

/// Runs migrations and records them in the `chy_migrations` table.
/// Build it with `chyabrung::db::migrations!()`.
#[derive(Default)]
pub struct Migrator {
    entries: Vec<Entry>,
}

impl std::fmt::Debug for Migrator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<&str> = self.entries.iter().map(|e| e.name.as_str()).collect();
        f.debug_struct("Migrator").field("migrations", &names).finish()
    }
}

const TABLE: &str = "chy_migrations";
/// MySQL locks belong to the whole server, so the name has the database in it.
const MYSQL_LOCK: &str = "CONCAT('chy_migrate_', MD5(DATABASE()))";

impl Migrator {
    /// An empty migrator.
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a migration from its `up` / `down` functions. `migrations!()`
    /// calls this for every file in `migrations/`.
    #[allow(clippy::should_implement_trait)]
    pub fn add(mut self, name: impl Into<String>, up: fn(&mut Schema), down: fn(&mut Schema)) -> Self {
        self.entries.push(Entry { name: name.into(), up, down });
        self
    }

    /// Make these the migrations of the plugin `name`, so that they can't be
    /// taken for those of the app:
    ///
    /// ```ignore
    /// pub fn migrator() -> Migrator {
    ///     chyabrung::db::migrations!().for_plugin("reports")
    /// }
    /// ```
    pub fn for_plugin(mut self, name: &str) -> Self {
        for entry in &mut self.entries {
            entry.name = format!("{name}::{}", entry.name);
        }
        self
    }

    /// Run the migrations of a plugin too:
    /// `chyabrung::db::migrations!().with(reports::migrator())`. All of them
    /// run in the order of their timestamps.
    pub fn with(mut self, plugin: Migrator) -> Self {
        self.entries.extend(plugin.entries);
        self
    }

    fn sorted(&self) -> Vec<&Entry> {
        let mut v: Vec<&Entry> = self.entries.iter().collect();
        fn file(e: &Entry) -> &str {
            e.name.split_once("::").map_or(&e.name, |(_, file)| file)
        }
        v.sort_by(|a, b| (file(a), &a.name).cmp(&(file(b), &b.name)));
        v
    }

    async fn ensure_table(db: &Db) -> Result<()> {
        let id = match db.dialect() {
            Dialect::Postgres => "BIGSERIAL PRIMARY KEY",
            Dialect::MySql => "BIGINT AUTO_INCREMENT PRIMARY KEY",
            Dialect::Sqlite => "INTEGER PRIMARY KEY AUTOINCREMENT",
        };
        let sql = format!(
            "CREATE TABLE IF NOT EXISTS {TABLE} (id {id}, migration VARCHAR(255) NOT NULL UNIQUE, batch BIGINT NOT NULL, applied_at VARCHAR(40) NOT NULL)"
        );
        if db.dialect() != Dialect::Postgres {
            return db.execute(&sql, Vec::<crate::Value>::new()).await.map(|_| ());
        }
        // PostgreSQL can fail when two servers create the same table at once.
        db.transaction(|tx| async move {
            Self::lock(&tx).await?;
            tx.execute(&sql, Vec::<crate::Value>::new()).await.map(|_| ())
        })
        .await
    }

    /// Wait until no other server is migrating this database. The lock ends
    /// with the transaction (on MySQL with [`unlock`](Self::unlock)).
    async fn lock(tx: &Db) -> Result<()> {
        let none = Vec::<crate::Value>::new;
        match tx.dialect() {
            Dialect::Postgres => tx.execute("SELECT pg_advisory_xact_lock(4853219077)", none()).await.map(|_| ()),
            // The first write of a transaction takes SQLite's write lock.
            Dialect::Sqlite => tx.execute(&format!("UPDATE {TABLE} SET batch = batch WHERE 1 = 0"), none()).await.map(|_| ()),
            Dialect::MySql => {
                let got: Vec<Option<i64>> = tx.select(&format!("SELECT GET_LOCK({MYSQL_LOCK}, 600)"), none()).await?;
                match got.first() {
                    Some(Some(1)) => Ok(()),
                    _ => Err(Error::unavailable("Another server has been migrating this database for 10 minutes; try again later")),
                }
            }
        }
    }

    /// End the transaction first, so the next server sees what this one did.
    async fn unlock<T>(tx: &Db, done: Result<T>) -> Result<T> {
        if tx.dialect() != Dialect::MySql {
            return done;
        }
        let none = Vec::<crate::Value>::new;
        let ended = tx.execute(if done.is_ok() { "COMMIT" } else { "ROLLBACK" }, none()).await;
        let _: Result<Vec<Option<i64>>> = tx.select(&format!("SELECT RELEASE_LOCK({MYSQL_LOCK})"), none()).await;
        done.and_then(|v| ended.map(|_| v))
    }

    async fn applied(db: &Db) -> Result<Vec<(String, i64)>> {
        #[derive(serde::Deserialize)]
        struct R {
            migration: String,
            batch: i64,
        }
        let rows: Vec<R> = db
            .select(&format!("SELECT migration, batch FROM {TABLE} ORDER BY id"), Vec::<crate::Value>::new())
            .await?;
        Ok(rows.into_iter().map(|r| (r.migration, r.batch)).collect())
    }

    /// MySQL refuses to drop a column that still has a foreign key.
    async fn drop_foreign_keys(tx: &Db, table: &str, column: &str) -> Result<()> {
        let d = tx.dialect();
        let keys: Vec<String> = tx
            .select(
                "SELECT CONSTRAINT_NAME AS name FROM information_schema.KEY_COLUMN_USAGE \
                 WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = ? AND COLUMN_NAME = ? AND REFERENCED_TABLE_NAME IS NOT NULL",
                [table, column],
            )
            .await?;
        for key in keys {
            tx.execute(&format!("ALTER TABLE {} DROP FOREIGN KEY {}", d.quote_ident(table), d.quote_ident(&key)), Vec::<crate::Value>::new()).await?;
        }
        Ok(())
    }

    /// SQLite refuses to drop a column that still has an index. Returns the
    /// statements that make the indexes again.
    async fn drop_indexes(tx: &Db, table: &str, column: &str) -> Result<Vec<String>> {
        let found: Vec<(String, String)> = tx
            .select(
                "SELECT DISTINCT m.name, m.sql FROM sqlite_master m JOIN pragma_index_info(m.name) i \
                 WHERE m.type = 'index' AND m.sql IS NOT NULL AND lower(m.tbl_name) = lower(?) AND lower(i.name) = lower(?)",
                [table, column],
            )
            .await?;
        for (name, _) in &found {
            tx.execute(&format!("DROP INDEX {}", tx.dialect().quote_ident(name)), Vec::<crate::Value>::new()).await?;
        }
        Ok(found.into_iter().map(|(_, sql)| sql).collect())
    }

    /// Run one migration. Returns `false` if another server did it meanwhile.
    async fn apply(db: &Db, entry: &Entry, up: bool, batch: i64) -> Result<bool> {
        let mut schema = Schema::new(db.dialect());
        if up {
            (entry.up)(&mut schema)
        } else {
            (entry.down)(&mut schema)
        }
        let schema = Arc::new(schema);
        let name = entry.name.clone();
        let work = |tx: Db| {
            let schema = schema.clone();
            let name = name.clone();
            async move {
                let recorded = Self::applied(&tx).await?.iter().any(|(n, _)| *n == name);
                if recorded == up {
                    return Ok(false);
                }
                let mut indexes = Vec::new();
                for (n, s) in schema.statements().iter().enumerate() {
                    let step = schema.step(n);
                    match step {
                        Some(Step::DropForeignKeys { table, column }) => Self::drop_foreign_keys(&tx, table, column).await?,
                        Some(Step::DropIndexes { table, column }) => indexes = Self::drop_indexes(&tx, table, column).await?,
                        _ => {}
                    }
                    tx.execute(s, Vec::<crate::Value>::new()).await?;
                    if step == Some(&Step::RestoreIndexes) {
                        for index in std::mem::take(&mut indexes) {
                            tx.execute(&index, Vec::<crate::Value>::new()).await?;
                        }
                    }
                }
                if up {
                    tx.execute(
                        &format!("INSERT INTO {TABLE} (migration, batch, applied_at) VALUES (?, ?, ?)"),
                        [crate::Value::from(name), batch.into(), crate::model::now().into()],
                    )
                    .await?;
                } else {
                    tx.execute(&format!("DELETE FROM {TABLE} WHERE migration = ?"), [name]).await?;
                }
                Ok(true)
            }
        };
        // MySQL commits after every schema change, so there the transaction
        // undoes nothing; it only keeps the lock on one connection.
        let result = db
            .transaction(|tx| async move {
                Self::lock(&tx).await?;
                let done = work(tx.clone()).await;
                Self::unlock(&tx, done).await
            })
            .await;
        db.clear_schema_cache();
        result.map_err(|e| {
            Error::internal(format!(
                "Migration `{}` failed while running {}: {}",
                entry.name,
                if up { "up" } else { "down" },
                e.message()
            ))
        })
    }

    /// Apply all pending migrations as a new batch. Returns applied names.
    ///
    /// When the app is started by `chy db:migrate`, `chy db:rollback`,
    /// `chy db:status`, `chy db:fresh` or `chy db:refresh` (the `CHY_MIGRATE`
    /// variable), this performs that command instead, prints the result and
    /// exits, so the app's own startup code runs its migrations for the CLI.
    pub async fn run(&self, db: &Db) -> Result<Vec<String>> {
        if let Some(cmd) = std::env::var("CHY_MIGRATE").ok().filter(|c| !c.is_empty()) {
            let code = match self.command(db, &cmd).await {
                Ok(()) => 0,
                Err(e) => {
                    eprintln!("\x1b[31merror:\x1b[0m {}", e.message());
                    1
                }
            };
            std::process::exit(code);
        }
        if chyabrung_core::check::only_looking() {
            return Ok(Vec::new());
        }
        self.apply_pending(db).await
    }

    /// Run a `chy db:*` command (`run`, `rollback:<steps>`, `status`, `fresh`, `refresh`), printing the result.
    pub async fn command(&self, db: &Db, cmd: &str) -> Result<()> {
        let tick = |s: String| println!("\x1b[32m✓\x1b[0m {s}");
        let (name, arg) = cmd.split_once(':').unwrap_or((cmd, ""));
        match name {
            "run" => {
                let done = self.apply_pending(db).await?;
                if done.is_empty() {
                    tick("nothing to migrate".into());
                }
                done.into_iter().for_each(|m| tick(format!("migrated {m}")));
            }
            "rollback" => {
                let steps = arg.parse().unwrap_or(1);
                let done = self.rollback_steps(db, steps).await?;
                if done.is_empty() {
                    tick("nothing to roll back".into());
                }
                done.into_iter().for_each(|m| tick(format!("rolled back {m}")));
            }
            "status" => {
                println!("{:<8} migration", "batch");
                for s in self.status(db).await? {
                    let b = s.batch.map(|b| b.to_string()).unwrap_or_else(|| "pending".into());
                    println!("{b:<8} {}", s.name);
                }
            }
            "fresh" => {
                Self::drop_all_tables(db).await?;
                let done = self.apply_pending(db).await?;
                tick(format!("fresh database, {} migrations applied", done.len()));
            }
            "refresh" => {
                let undone = self.reset(db).await?;
                let done = self.apply_pending(db).await?;
                tick(format!("{} migrations rolled back, {} applied", undone.len(), done.len()));
            }
            other => return Err(Error::internal(format!("unknown migration command `{other}`"))),
        }
        Ok(())
    }

    /// Drop every table and view of the database, also those no migration made.
    async fn drop_all_tables(db: &Db) -> Result<()> {
        let dialect = db.dialect();
        let names = |sql: &'static str| db.select::<String>(sql, Vec::<crate::Value>::new());
        let quoted = |names: Vec<String>| names.iter().map(|n| dialect.quote_ident(n)).collect::<Vec<_>>();
        let drop = |kind: &str, names: Vec<String>| -> String {
            quoted(names).iter().map(|n| format!("DROP {kind} IF EXISTS {n};\n")).collect()
        };
        // One script runs on one connection, so switching foreign keys off covers every drop.
        let script = match dialect {
            Dialect::Sqlite => {
                let views = names("SELECT name FROM sqlite_master WHERE type = 'view'").await?;
                // A search index owns its helper tables: dropping it drops them too.
                let indexes = names("SELECT name FROM sqlite_master WHERE type = 'table' AND sql LIKE 'CREATE VIRTUAL TABLE%'").await?;
                let tables = names(
                    "SELECT name FROM pragma_table_list WHERE schema = 'main' AND type = 'table' AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\'",
                )
                .await?;
                format!(
                    "PRAGMA foreign_keys = OFF;\n{}{}{}PRAGMA foreign_keys = ON;",
                    drop("VIEW", views),
                    drop("TABLE", indexes),
                    drop("TABLE", tables)
                )
            }
            Dialect::MySql => {
                let views = names("SELECT TABLE_NAME AS name FROM information_schema.TABLES WHERE TABLE_SCHEMA = DATABASE() AND TABLE_TYPE = 'VIEW'").await?;
                let tables =
                    names("SELECT TABLE_NAME AS name FROM information_schema.TABLES WHERE TABLE_SCHEMA = DATABASE() AND TABLE_TYPE = 'BASE TABLE'")
                        .await?;
                format!("SET FOREIGN_KEY_CHECKS = 0;\n{}{}SET FOREIGN_KEY_CHECKS = 1;", drop("VIEW", views), drop("TABLE", tables))
            }
            Dialect::Postgres => {
                // Tables that belong to an extension (such as PostGIS) stay.
                let rows = "SELECT c.relname::text AS name FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                            WHERE n.nspname = current_schema() AND NOT EXISTS \
                            (SELECT 1 FROM pg_depend d WHERE d.objid = c.oid AND d.deptype = 'e')";
                let mut script = String::new();
                for (kind, relkind) in [("VIEW", "'v'"), ("MATERIALIZED VIEW", "'m'"), ("TABLE", "'r', 'p'")] {
                    let found: Vec<String> =
                        db.select(&format!("{rows} AND c.relkind IN ({relkind})"), Vec::<crate::Value>::new()).await?;
                    for name in quoted(found) {
                        script.push_str(&format!("DROP {kind} IF EXISTS {name} CASCADE;\n"));
                    }
                }
                script
            }
        };
        if script.is_empty() {
            return Ok(());
        }
        db.execute_script(&script).await
    }

    async fn apply_pending(&self, db: &Db) -> Result<Vec<String>> {
        Self::ensure_table(db).await?;
        let applied = Self::applied(db).await?;
        let batch = applied.iter().map(|(_, b)| *b).max().unwrap_or(0) + 1;
        let mut done = Vec::new();
        for entry in self.sorted() {
            if applied.iter().any(|(n, _)| *n == entry.name) {
                continue;
            }
            if !Self::apply(db, entry, true, batch).await? {
                continue;
            }
            tracing::info!("migrated: {}", entry.name);
            done.push(entry.name.clone());
        }
        Ok(done)
    }

    /// Roll back the last batch. Returns rolled back names.
    pub async fn rollback(&self, db: &Db) -> Result<Vec<String>> {
        self.rollback_steps(db, 1).await
    }

    /// Roll back the last `steps` batches.
    pub async fn rollback_steps(&self, db: &Db, steps: u32) -> Result<Vec<String>> {
        Self::ensure_table(db).await?;
        let applied = Self::applied(db).await?;
        let mut batches: Vec<i64> = applied.iter().map(|(_, b)| *b).collect();
        batches.sort_unstable();
        batches.dedup();
        let targets: Vec<i64> = batches.into_iter().rev().take(steps as usize).collect();
        let mut names: Vec<(String, i64)> = applied.into_iter().filter(|(_, b)| targets.contains(b)).collect();
        names.reverse();
        let mut done = Vec::new();
        for (name, batch) in names {
            let entry = self.entries.iter().find(|e| e.name == name).ok_or_else(|| {
                Error::internal(match name.split_once("::") {
                    Some((plugin, _)) => format!("Cannot roll back `{name}`: the migrations of the plugin `{plugin}` are not in `migrator()` any more"),
                    None => format!("Cannot roll back `{name}`: there is no migrations/{name}.rs any more"),
                })
            })?;
            if !Self::apply(db, entry, false, batch).await? {
                continue;
            }
            tracing::info!("rolled back: {name}");
            done.push(name);
        }
        Ok(done)
    }

    /// Roll back everything.
    pub async fn reset(&self, db: &Db) -> Result<Vec<String>> {
        self.rollback_steps(db, u32::MAX).await
    }

    /// Status of every known migration.
    pub async fn status(&self, db: &Db) -> Result<Vec<MigrationStatus>> {
        Self::ensure_table(db).await?;
        let applied = Self::applied(db).await?;
        Ok(self
            .sorted()
            .into_iter()
            .map(|e| MigrationStatus {
                name: e.name.clone(),
                batch: applied.iter().find(|(n, _)| *n == e.name).map(|(_, b)| *b),
            })
            .collect())
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_migration_forgets_the_known_columns() {
        let db = Db::connect("sqlite::memory:").await.unwrap();
        db.types.write().unwrap().insert("posts".into(), Default::default());
        let m = Migrator::new().add("1_posts", |s| s.create("posts", |t| { t.id(); }), |s| s.drop_if_exists("posts"));
        m.command(&db, "run").await.unwrap();
        assert!(db.types.read().unwrap().is_empty());
    }
}
