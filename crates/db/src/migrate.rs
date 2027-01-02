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
use crate::schema::{index_name, Schema, Step};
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

/// An index or unique rule as the database has it.
struct Index {
    name: String,
    unique: bool,
    /// Made by a `UNIQUE` in the table, so it is dropped as a constraint.
    constraint: bool,
    columns: Vec<String>,
    /// The name to use in a statement; on SQLite the statement that made it.
    sql: String,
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

/// What MySQL answers to a statement it does not know.
fn is_syntax_error(e: &Error) -> bool {
    matches!(e.downcast_ref::<sqlx::Error>(), Some(sqlx::Error::Database(d)) if d.code().as_deref() == Some("42000") && d.message().contains("SQL syntax"))
}

/// What follows the name of a column in `SHOW CREATE TABLE`, which has a line for each.
fn column_definition<'a>(made: &'a str, quoted: &str) -> Option<&'a str> {
    let lines = made.lines().map(str::trim);
    let mut found = lines.filter_map(|line| line.get(..quoted.len()).filter(|name| name.eq_ignore_ascii_case(quoted)).map(|_| &line[quoted.len()..]));
    Some(found.next()?.trim().trim_end_matches(','))
}

/// The command of `chy db:*`, when it started the app.
#[doc(hidden)]
pub fn asked_command() -> Option<String> {
    std::env::var("CHY_MIGRATE").ok().filter(|c| !c.is_empty())
}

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

    /// Drop the foreign keys of a column (not on SQLite) and return how many
    /// there were. With `alone`, those over several columns stay.
    async fn drop_foreign_keys(tx: &Db, table: &str, column: &str, alone: bool) -> Result<usize> {
        let d = tx.dialect();
        let (sql, kind, of) = match d {
            Dialect::Sqlite => return Ok(0),
            Dialect::MySql => (
                "SELECT k.CONSTRAINT_NAME AS name, (SELECT COUNT(*) FROM information_schema.KEY_COLUMN_USAGE a \
                 WHERE a.TABLE_SCHEMA = k.TABLE_SCHEMA AND a.TABLE_NAME = k.TABLE_NAME AND a.CONSTRAINT_NAME = k.CONSTRAINT_NAME) AS width \
                 FROM information_schema.KEY_COLUMN_USAGE k \
                 WHERE k.TABLE_SCHEMA = DATABASE() AND k.TABLE_NAME = ? AND k.COLUMN_NAME = ? AND k.REFERENCED_TABLE_NAME IS NOT NULL",
                "FOREIGN KEY",
                table.to_string(),
            ),
            Dialect::Postgres => (
                "SELECT c.conname::text AS name, cardinality(c.conkey)::bigint AS width FROM pg_constraint c \
                 JOIN pg_attribute a ON a.attrelid = c.conrelid AND a.attnum = ANY (c.conkey) \
                 WHERE c.contype = 'f' AND c.conrelid = to_regclass(?) AND a.attname::text = ?",
                "CONSTRAINT",
                d.quote_ident(table),
            ),
        };
        let keys: Vec<(String, i64)> = tx.select(sql, [of.as_str(), column]).await?;
        let mut dropped = 0;
        for (key, _) in keys.iter().filter(|(_, width)| !alone || *width == 1) {
            let key = format!("ALTER TABLE {} DROP {kind} {}", d.quote_ident(table), d.quote_ident(key));
            tx.execute(&key, Vec::<crate::Value>::new()).await?;
            dropped += 1;
        }
        Ok(dropped)
    }

    /// The foreign key a column has by itself, as SQLite writes it after a column.
    async fn sqlite_foreign_key(tx: &Db, table: &str, column: &str) -> Result<Option<String>> {
        #[derive(serde::Deserialize)]
        struct Key {
            target: String,
            key: Option<String>,
            on_update: String,
            on_delete: String,
        }
        let found: Vec<Key> = tx
            .select(
                "SELECT \"table\" AS target, \"to\" AS key, on_update, on_delete FROM pragma_foreign_key_list(?1) k \
                 WHERE lower(\"from\") = lower(?2) AND (SELECT COUNT(*) FROM pragma_foreign_key_list(?1) a WHERE a.id = k.id) = 1",
                [table, column],
            )
            .await?;
        let d = tx.dialect();
        let sql: Vec<String> = found
            .iter()
            .map(|k| {
                let to = k.key.as_ref().map(|key| format!(" ({})", d.quote_ident(key))).unwrap_or_default();
                format!("REFERENCES {}{to} ON UPDATE {} ON DELETE {}", d.quote_ident(&k.target), k.on_update, k.on_delete)
            })
            .collect();
        Ok(Some(sql.join(" ")).filter(|sql| !sql.is_empty()))
    }

    /// SQLite can't drop a foreign key: a column without one takes the place of the old one.
    async fn sqlite_drop_foreign(tx: &Db, table: &str, column: &str) -> Result<usize> {
        if Self::sqlite_foreign_key(tx, table, column).await?.is_none() {
            return Ok(0);
        }
        let found: Vec<(String, String, i64, Option<String>)> = tx
            .select("SELECT name, type, \"notnull\", dflt_value FROM pragma_table_info(?) WHERE lower(name) = lower(?)", [table, column])
            .await?;
        let Some((name, ty, required, default)) = found.into_iter().next() else { return Ok(0) };
        let d = tx.dialect();
        let (on, temporary, name) = (d.quote_ident(table), d.quote_ident(&format!("chy_new_{name}")), d.quote_ident(&name));
        if required == 1 && default.is_none() {
            tracing::warn!("SQLite can't keep the column `{table}.{column}` required without its foreign key, so it allows NULL now");
        }
        let null = if required == 1 && default.is_some() { "NOT NULL" } else { "NULL" };
        let default = default.map(|v| format!(" DEFAULT {v}")).unwrap_or_default();
        let none = Vec::<crate::Value>::new;
        tx.execute(&format!("ALTER TABLE {on} ADD COLUMN {temporary} {ty} {null}{default}"), none()).await?;
        tx.execute(&format!("UPDATE {on} SET {temporary} = {name}"), none()).await?;
        let indexes = Self::drop_indexes(tx, table, column).await?;
        tx.execute(&format!("ALTER TABLE {on} DROP COLUMN {name}"), none()).await?;
        tx.execute(&format!("ALTER TABLE {on} RENAME COLUMN {temporary} TO {name}"), none()).await?;
        for index in indexes {
            tx.execute(&index, none()).await?;
        }
        Ok(1)
    }

    /// The indexes and unique rules of a table, without its primary key.
    async fn indexes(tx: &Db, table: &str) -> Result<Vec<Index>> {
        #[derive(serde::Deserialize)]
        struct Part {
            name: String,
            is_unique: i64,
            is_constraint: i64,
            col: Option<String>,
            made: Option<String>,
        }
        let d = tx.dialect();
        let (sql, of) = match d {
            Dialect::Sqlite => (
                "SELECT m.name AS name, l.\"unique\" AS is_unique, 0 AS is_constraint, i.name AS col, m.sql AS made FROM sqlite_master m \
                 JOIN pragma_index_list(m.tbl_name) l ON l.name = m.name JOIN pragma_index_info(m.name) i \
                 WHERE m.type = 'index' AND m.sql IS NOT NULL AND lower(m.tbl_name) = lower(?) ORDER BY m.name, i.seqno",
                table.to_string(),
            ),
            Dialect::MySql => (
                "SELECT INDEX_NAME AS name, CASE WHEN NON_UNIQUE = 0 THEN 1 ELSE 0 END AS is_unique, 0 AS is_constraint, \
                 COLUMN_NAME AS col, NULL AS made FROM information_schema.STATISTICS \
                 WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = ? AND INDEX_NAME <> 'PRIMARY' AND INDEX_TYPE <> 'FULLTEXT' \
                 ORDER BY INDEX_NAME, SEQ_IN_INDEX",
                table.to_string(),
            ),
            Dialect::Postgres => (
                "SELECT c.relname::text AS name, CASE WHEN i.indisunique THEN 1 ELSE 0 END::bigint AS is_unique, \
                 CASE WHEN u.oid IS NULL THEN 0 ELSE 1 END::bigint AS is_constraint, a.attname::text AS col, \
                 i.indexrelid::regclass::text AS made FROM pg_index i JOIN pg_class c ON c.oid = i.indexrelid \
                 CROSS JOIN LATERAL unnest(i.indkey::int2[]) WITH ORDINALITY k (attnum, place) \
                 LEFT JOIN pg_attribute a ON a.attrelid = i.indrelid AND a.attnum = k.attnum \
                 LEFT JOIN pg_constraint u ON u.conindid = i.indexrelid AND u.contype = 'u' \
                 WHERE i.indrelid = to_regclass(?) AND NOT i.indisprimary ORDER BY c.relname, k.place",
                d.quote_ident(table),
            ),
        };
        let parts: Vec<Part> = tx.select(sql, [of.as_str()]).await?;
        let mut out: Vec<Index> = Vec::new();
        for p in parts {
            if out.last().map(|i| &i.name) != Some(&p.name) {
                let sql = p.made.unwrap_or_else(|| d.quote_ident(&p.name));
                out.push(Index { name: p.name, unique: p.is_unique == 1, constraint: p.is_constraint == 1, columns: Vec::new(), sql });
            }
            if let Some(index) = out.last_mut() {
                index.columns.push(p.col.unwrap_or_default());
            }
        }
        Ok(out)
    }

    /// Drop the index over exactly these columns.
    async fn drop_index(tx: &Db, table: &str, columns: &[String], unique: bool) -> Result<()> {
        let d = tx.dialect();
        let on = d.quote_ident(table);
        let found: Vec<Index> = Self::indexes(tx, table).await?.into_iter().filter(|i| i.unique == unique && i.columns == columns).collect();
        if found.is_empty() {
            let kind = if unique { "unique rule" } else { "index" };
            return Err(Error::internal(format!("The table `{table}` has no {kind} over the columns {columns:?}")));
        }
        for index in found {
            let sql = match d {
                Dialect::MySql => format!("DROP INDEX {} ON {on}", index.sql),
                Dialect::Postgres if index.constraint => format!("ALTER TABLE {on} DROP CONSTRAINT {}", d.quote_ident(&index.name)),
                Dialect::Postgres => format!("DROP INDEX {}", index.sql),
                Dialect::Sqlite => format!("DROP INDEX {}", d.quote_ident(&index.name)),
            };
            tx.execute(&sql, Vec::<crate::Value>::new()).await?;
        }
        Ok(())
    }

    /// Rename a column on MariaDB before 10.5 and MySQL before 8, which have no
    /// `RENAME COLUMN`: `CHANGE` needs the whole definition of the column.
    async fn change_name(tx: &Db, table: &str, from: &str, to: &str) -> Result<u64> {
        let d = tx.dialect();
        let (on, old, new) = (d.quote_ident(table), d.quote_ident(from), d.quote_ident(to));
        let made: Option<serde_json::Value> = tx.select_one(&format!("SHOW CREATE TABLE {on}"), Vec::<crate::Value>::new()).await?;
        let definition = made.as_ref().and_then(|row| column_definition(row["Create Table"].as_str()?, &old));
        let definition = definition.ok_or_else(|| Error::internal(format!("The table `{table}` has no column `{from}` to rename")))?;
        // The rule of a JSON column names the column itself.
        let definition = match definition.rsplit_once(" CHECK (") {
            Some((start, rule)) if !rule.contains('\'') => format!("{start} CHECK ({}", rule.replace(&old, &new)),
            _ => definition.to_string(),
        };
        tx.execute(&format!("ALTER TABLE {on} CHANGE COLUMN {old} {new} {definition}"), Vec::<crate::Value>::new()).await
    }

    /// The name of an index comes from its table and columns. Without this, a
    /// new column with the old name could not have an index any more.
    async fn rename_indexes(tx: &Db, table: &str, old_table: &str, column: Option<&(String, String)>) -> Result<()> {
        let d = tx.dialect();
        let none = Vec::<crate::Value>::new;
        let all = Self::indexes(tx, table).await?;
        for index in &all {
            let old: Vec<String> = index
                .columns
                .iter()
                .map(|c| column.filter(|(_, to)| to == c).map_or(c, |(from, _)| from).clone())
                .collect();
            let (before, after) = (index_name(old_table, &old, index.unique), index_name(table, &index.columns, index.unique));
            if index.constraint || index.name != before || before == after || all.iter().any(|i| i.name == after) {
                continue;
            }
            let (from, to) = (d.quote_ident(&before), d.quote_ident(&after));
            match d {
                Dialect::MySql => {
                    let on = d.quote_ident(table);
                    match tx.execute(&format!("ALTER TABLE {on} RENAME INDEX {from} TO {to}"), none()).await {
                        Ok(done) => done,
                        // MariaDB before 10.5 can't rename an index, but make it again.
                        Err(_) => {
                            let columns: Vec<String> = index.columns.iter().map(|c| d.quote_ident(c)).collect();
                            let unique = if index.unique { "UNIQUE " } else { "" };
                            let sql = format!("ALTER TABLE {on} DROP INDEX {from}, ADD {unique}INDEX {to} ({})", columns.join(", "));
                            tx.execute(&sql, none()).await?
                        }
                    }
                }
                Dialect::Postgres => tx.execute(&format!("ALTER INDEX {} RENAME TO {to}", index.sql), none()).await?,
                Dialect::Sqlite => {
                    let made = index.sql.replacen(&from, &to, 1);
                    if made == index.sql {
                        continue;
                    }
                    tx.execute(&format!("DROP INDEX {from}"), none()).await?;
                    tx.execute(&made, none()).await?
                }
            };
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
                    let mut sql = std::borrow::Cow::Borrowed(s.as_str());
                    match step {
                        Some(Step::DropForeignKeys { table, column, alone }) => {
                            Self::drop_foreign_keys(&tx, table, column, *alone).await?;
                        }
                        Some(Step::DropIndexes { table, column }) => indexes = Self::drop_indexes(&tx, table, column).await?,
                        Some(Step::KeepForeignKey { table, column }) => {
                            if let Some(key) = Self::sqlite_foreign_key(&tx, table, column).await? {
                                sql = format!("{s} {key}").into();
                            }
                        }
                        Some(Step::DropForeign { table, column }) => {
                            let dropped = match tx.dialect() {
                                Dialect::Sqlite => Self::sqlite_drop_foreign(&tx, table, column).await?,
                                _ => Self::drop_foreign_keys(&tx, table, column, true).await?,
                            };
                            if dropped == 0 {
                                return Err(Error::internal(format!("The column `{table}.{column}` has no foreign key")));
                            }
                            continue;
                        }
                        Some(Step::DropIndex { table, columns, unique }) => {
                            Self::drop_index(&tx, table, columns, *unique).await?;
                            continue;
                        }
                        _ => {}
                    }
                    let mut done = tx.execute(&sql, Vec::<crate::Value>::new()).await;
                    if let (Err(e), Some(Step::RenameIndexes { table, column: Some((from, to)), .. })) = (&done, step) {
                        if tx.dialect() == Dialect::MySql && is_syntax_error(e) {
                            done = Self::change_name(&tx, table, from, to).await;
                        }
                    }
                    if let Err(e) = done {
                        if e.message().contains("Cannot add a REFERENCES column with non-NULL default") {
                            return Err(Error::internal(format!(
                                "SQLite can't give a column both a foreign key and a default when the table has rows: \
                                 write `.nullable()` instead of `.default(..)`, and fill in the rows with `schema.raw(\"UPDATE ...\")`. It was: {sql}"
                            )));
                        }
                        return Err(e);
                    }
                    match step {
                        Some(Step::RestoreIndexes) => {
                            for index in std::mem::take(&mut indexes) {
                                tx.execute(&index, Vec::<crate::Value>::new()).await?;
                            }
                        }
                        Some(Step::RenameIndexes { table, old_table, column }) => {
                            Self::rename_indexes(&tx, table, old_table, column.as_ref()).await?;
                        }
                        _ => {}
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
        if let Some(cmd) = asked_command() {
            // `--tenants` is about the databases of the tenants, which come after this one.
            if std::env::var_os("CHY_TENANTS").is_some() {
                return Ok(Vec::new());
            }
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
