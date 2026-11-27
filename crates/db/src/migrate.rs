//! Migrations with up/down, in Rust or as SQL files.
//!
//! SQL migrations live in a directory as pairs of files:
//! `20240101120000_create_users.up.sql` and `20240101120000_create_users.down.sql`.
//! Rust migrations implement [`Migration`]. Both are applied in name order;
//! each `run` is a *batch*, and `rollback` undoes the last batch.

use crate::db::Db;
use crate::dialect::Dialect;
use crate::schema::Schema;
use chyabrung_core::{Error, Result};
use std::path::Path;

/// A migration written in Rust using the [`Schema`] builder.
pub trait Migration: Send + Sync {
    /// Unique, sortable name (prefix with a timestamp).
    fn name(&self) -> &str;
    /// Apply.
    fn up(&self, schema: &mut Schema);
    /// Revert.
    fn down(&self, schema: &mut Schema);
}

enum Source {
    Rust(Box<dyn Migration>),
    Sql { name: String, up: String, down: String },
}

impl Source {
    fn name(&self) -> &str {
        match self {
            Source::Rust(m) => m.name(),
            Source::Sql { name, .. } => name,
        }
    }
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
#[derive(Default)]
pub struct Migrator {
    sources: Vec<Source>,
}

impl std::fmt::Debug for Migrator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<&str> = self.sources.iter().map(Source::name).collect();
        f.debug_struct("Migrator").field("migrations", &names).finish()
    }
}

const TABLE: &str = "chy_migrations";

impl Migrator {
    /// An empty migrator.
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a Rust migration.
    #[allow(clippy::should_implement_trait)]
    pub fn add(mut self, m: impl Migration + 'static) -> Self {
        self.sources.push(Source::Rust(Box::new(m)));
        self
    }

    /// Add an SQL migration from strings.
    pub fn add_sql(mut self, name: impl Into<String>, up: impl Into<String>, down: impl Into<String>) -> Self {
        self.sources.push(Source::Sql { name: name.into(), up: up.into(), down: down.into() });
        self
    }

    /// Load `*.up.sql` / `*.down.sql` pairs from a directory (missing dir = no migrations).
    pub fn dir(mut self, path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        if !path.exists() {
            return Ok(self);
        }
        let mut entries: Vec<_> = std::fs::read_dir(path)
            .map_err(|e| Error::internal(format!("Cannot read migrations dir {}: {e}", path.display())))?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.to_string_lossy().ends_with(".up.sql"))
            .collect();
        entries.sort();
        for up_path in entries {
            let file = up_path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
            let name = file.trim_end_matches(".up.sql").to_string();
            let down_path = up_path.with_file_name(format!("{name}.down.sql"));
            let up = std::fs::read_to_string(&up_path)?;
            let down = std::fs::read_to_string(&down_path).unwrap_or_default();
            self.sources.push(Source::Sql { name, up, down });
        }
        Ok(self)
    }

    fn sorted(&self) -> Vec<&Source> {
        let mut v: Vec<&Source> = self.sources.iter().collect();
        v.sort_by(|a, b| a.name().cmp(b.name()));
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

    fn statements(src: &Source, dialect: Dialect, up: bool) -> Vec<String> {
        match src {
            Source::Rust(m) => {
                let mut s = Schema::new(dialect);
                if up {
                    m.up(&mut s)
                } else {
                    m.down(&mut s)
                }
                s.into_statements()
            }
            Source::Sql { up: u, down: d, .. } => {
                let sql = if up { u } else { d };
                if sql.trim().is_empty() {
                    vec![]
                } else {
                    vec![sql.clone()]
                }
            }
        }
    }

    async fn apply(db: &Db, src: &Source, up: bool, batch: i64) -> Result<()> {
        let stmts = Self::statements(src, db.dialect(), up);
        let name = src.name().to_string();
        let is_sql_file = matches!(src, Source::Sql { .. });
        let work = |tx: Db| {
            let stmts = stmts.clone();
            let name = name.clone();
            async move {
                for s in &stmts {
                    if is_sql_file {
                        tx.execute_script(s).await?;
                    } else {
                        tx.execute(s, Vec::<crate::Value>::new()).await?;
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
                src.name(),
                if up { "up" } else { "down" },
                e.message()
            ))
        })
    }

    /// Apply all pending migrations as a new batch. Returns applied names.
    pub async fn run(&self, db: &Db) -> Result<Vec<String>> {
        Self::ensure_table(db).await?;
        let applied = Self::applied(db).await?;
        let batch = applied.iter().map(|(_, b)| *b).max().unwrap_or(0) + 1;
        let mut done = Vec::new();
        for src in self.sorted() {
            if applied.iter().any(|(n, _)| n == src.name()) {
                continue;
            }
            Self::apply(db, src, true, batch).await?;
            tracing::info!("migrated: {}", src.name());
            done.push(src.name().to_string());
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
            let src = self
                .sources
                .iter()
                .find(|s| s.name() == name)
                .ok_or_else(|| Error::internal(format!("Cannot roll back `{name}`: migration source not found")))?;
            Self::apply(db, src, false, batch).await?;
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
            .map(|s| MigrationStatus {
                name: s.name().to_string(),
                batch: applied.iter().find(|(n, _)| n == s.name()).map(|(_, b)| *b),
            })
            .collect())
    }
}
