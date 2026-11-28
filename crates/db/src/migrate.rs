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
use crate::schema::Schema;
use chyabrung_core::{Error, Result};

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

    fn sorted(&self) -> Vec<&Entry> {
        let mut v: Vec<&Entry> = self.entries.iter().collect();
        v.sort_by(|a, b| a.name.cmp(&b.name));
        v
    }

    async fn ensure_table(db: &Db) -> Result<()> {
        let id = match db.dialect() {
            Dialect::Postgres => "BIGSERIAL PRIMARY KEY",
            Dialect::MySql => "BIGINT AUTO_INCREMENT PRIMARY KEY",
            Dialect::Sqlite => "INTEGER PRIMARY KEY AUTOINCREMENT",
        };
        db.execute(
            &format!(
                "CREATE TABLE IF NOT EXISTS {TABLE} (id {id}, migration VARCHAR(255) NOT NULL UNIQUE, batch BIGINT NOT NULL, applied_at VARCHAR(40) NOT NULL)"
            ),
            Vec::<crate::Value>::new(),
        )
        .await
        .map(|_| ())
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

    async fn apply(db: &Db, entry: &Entry, up: bool, batch: i64) -> Result<()> {
        let mut schema = Schema::new(db.dialect());
        if up {
            (entry.up)(&mut schema)
        } else {
            (entry.down)(&mut schema)
        }
        let stmts = schema.into_statements();
        let name = entry.name.clone();
        let work = |tx: Db| {
            let stmts = stmts.clone();
            let name = name.clone();
            async move {
                for s in &stmts {
                    tx.execute(s, Vec::<crate::Value>::new()).await?;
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
                Ok(())
            }
        };
        let result = if db.dialect() == Dialect::MySql {
            // MySQL DDL auto-commits; transactions would give a false sense of safety.
            work(db.clone()).await
        } else {
            db.transaction(work).await
        };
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
    /// When the app is started by `chy migrate`, `chy migrate:rollback`,
    /// `chy migrate:status` or `chy migrate:fresh` (the `CHY_MIGRATE`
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
        self.apply_pending(db).await
    }

    /// Run a `chy migrate*` command (`run`, `rollback:<steps>`, `status`, `fresh`), printing the result.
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
                self.reset(db).await?;
                let done = self.apply_pending(db).await?;
                tick(format!("fresh database, {} migrations applied", done.len()));
            }
            other => return Err(Error::internal(format!("unknown migration command `{other}`"))),
        }
        Ok(())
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
            Self::apply(db, entry, true, batch).await?;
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
                Error::internal(format!("Cannot roll back `{name}`: there is no migrations/{name}.rs any more"))
            })?;
            Self::apply(db, entry, false, batch).await?;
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
