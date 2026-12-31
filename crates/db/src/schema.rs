//! A portable schema builder for migrations.
//!
//! ```
//! use chyabrung_db::{Schema, Dialect};
//! let mut s = Schema::new(Dialect::Sqlite);
//! s.create("users", |t| {
//!     t.id();
//!     t.string("name");
//!     t.string("email").unique();
//!     t.boolean("active").default(true);
//!     t.foreign_id("team_id").nullable().references("teams", "id").on_delete("cascade");
//!     t.timestamps();
//! });
//! assert!(s.statements()[0].starts_with("CREATE TABLE"));
//! ```
//!
//! Types map to each database's native type where it has one: on Postgres
//! `timestamp` is `TIMESTAMPTZ`, `json` is `JSONB`, `uuid` is `UUID` and
//! `date` is `DATE`; MySQL uses `JSON` and `DATE`. Timestamps are written as
//! RFC 3339 strings (see `Timestamp`) and read back the same way. MySQL
//! and SQLite store timestamps as text because MySQL `DATETIME` rejects
//! RFC 3339 time zone offsets.

use crate::dialect::Dialect;
use crate::value::Value;

#[derive(Debug, Clone, PartialEq)]
enum ColType {
    Id,
    String(u32),
    Text,
    Integer,
    BigInteger,
    Float,
    Boolean,
    Json,
    Timestamp,
    Date,
    Uuid,
    Binary,
    Decimal(u8, u8),
}

/// A column definition. Modifiers chain: `t.string("x").nullable().unique()`.
#[derive(Debug, Clone)]
pub struct ColumnDef {
    name: String,
    ty: ColType,
    nullable: bool,
    unique: bool,
    index: bool,
    default: Option<Value>,
    references: Option<(String, String)>,
    on_delete: Option<String>,
}

impl ColumnDef {
    fn new(name: &str, ty: ColType) -> Self {
        Self {
            name: name.to_string(),
            ty,
            nullable: false,
            unique: false,
            index: false,
            default: None,
            references: None,
            on_delete: None,
        }
    }
    /// Allow `NULL`.
    pub fn nullable(&mut self) -> &mut Self {
        self.nullable = true;
        self
    }
    /// Add a `UNIQUE` constraint.
    pub fn unique(&mut self) -> &mut Self {
        self.unique = true;
        self
    }
    /// Create an index on this column.
    pub fn index(&mut self) -> &mut Self {
        self.index = true;
        self
    }
    /// Set a default value.
    pub fn default(&mut self, v: impl Into<Value>) -> &mut Self {
        self.default = Some(v.into());
        self
    }
    /// Add a foreign key reference.
    pub fn references(&mut self, table: &str, column: &str) -> &mut Self {
        self.references = Some((table.to_string(), column.to_string()));
        self
    }
    /// A foreign key to the table named after this column: `user_id` →
    /// `users (id)`, `blog_post_id` → `blog_posts (id)`.
    ///
    /// ```ignore
    /// table.foreign_id("user_id").constrained().cascade_on_delete();
    /// ```
    pub fn constrained(&mut self) -> &mut Self {
        let base = self.name.strip_suffix("_id").unwrap_or(&self.name).to_string();
        self.references(&plural(&base), "id")
    }

    /// A foreign key to `table (id)`: `table.foreign_id("author_id").constrained_to("users")`.
    pub fn constrained_to(&mut self, table: &str) -> &mut Self {
        self.references(table, "id")
    }

    /// Delete this row when the referenced row is deleted.
    pub fn cascade_on_delete(&mut self) -> &mut Self {
        self.on_delete("cascade")
    }

    /// Set this column to `NULL` when the referenced row is deleted (make it `nullable()`).
    pub fn null_on_delete(&mut self) -> &mut Self {
        self.on_delete("set null")
    }

    /// Refuse to delete a referenced row while this row points at it.
    pub fn restrict_on_delete(&mut self) -> &mut Self {
        self.on_delete("restrict")
    }

    /// `ON DELETE` action: `cascade`, `set null`, `restrict`.
    pub fn on_delete(&mut self, action: &str) -> &mut Self {
        // An unknown one is kept, so that the database refuses the migration.
        self.on_delete = Some(action.to_ascii_uppercase());
        self
    }

    fn sql(&self, d: Dialect) -> String {
        let ty = match (&self.ty, d) {
            (ColType::Id, Dialect::Postgres) => "BIGSERIAL PRIMARY KEY".to_string(),
            (ColType::Id, Dialect::MySql) => "BIGINT AUTO_INCREMENT PRIMARY KEY".to_string(),
            (ColType::Id, Dialect::Sqlite) => "INTEGER PRIMARY KEY AUTOINCREMENT".to_string(),
            (ColType::String(n), _) => format!("VARCHAR({n})"),
            (ColType::Json, Dialect::Postgres) => "JSONB".to_string(),
            (ColType::Json, Dialect::MySql) => "JSON".to_string(),
            (ColType::Text, Dialect::MySql) => "LONGTEXT".to_string(),
            (ColType::Text | ColType::Json, _) => "TEXT".to_string(),
            (ColType::Decimal(p, sc), Dialect::Sqlite) => { let _ = (p, sc); "NUMERIC".to_string() }
            (ColType::Decimal(p, sc), _) => format!("DECIMAL({p}, {sc})"),
            (ColType::Integer, _) => "INTEGER".to_string(),
            (ColType::BigInteger, Dialect::Sqlite) => "INTEGER".to_string(),
            (ColType::BigInteger, _) => "BIGINT".to_string(),
            (ColType::Float, Dialect::Postgres) => "DOUBLE PRECISION".to_string(),
            (ColType::Float, Dialect::MySql) => "DOUBLE".to_string(),
            (ColType::Float, Dialect::Sqlite) => "REAL".to_string(),
            (ColType::Boolean, Dialect::Sqlite) => "INTEGER".to_string(),
            (ColType::Boolean, _) => "BOOLEAN".to_string(),
            (ColType::Timestamp, Dialect::Postgres) => "TIMESTAMPTZ".to_string(),
            (ColType::Timestamp, _) => "VARCHAR(40)".to_string(),
            (ColType::Date, Dialect::Postgres | Dialect::MySql) => "DATE".to_string(),
            (ColType::Date, _) => "VARCHAR(10)".to_string(),
            (ColType::Uuid, Dialect::Postgres) => "UUID".to_string(),
            (ColType::Uuid, _) => "VARCHAR(36)".to_string(),
            (ColType::Binary, Dialect::Postgres) => "BYTEA".to_string(),
            (ColType::Binary, Dialect::MySql) => "LONGBLOB".to_string(),
            (ColType::Binary, _) => "BLOB".to_string(),
        };
        let mut s = format!("{} {ty}", d.quote_ident(&self.name));
        if self.ty != ColType::Id {
            s.push_str(if self.nullable { " NULL" } else { " NOT NULL" });
        }
        if let Some(v) = &self.default {
            s.push_str(&format!(" DEFAULT {}", d.literal(v)));
        }
        if self.unique {
            s.push_str(" UNIQUE");
        }
        // Written with the column on SQLite, which can then drop it again.
        if d == Dialect::Sqlite {
            if let Some(references) = self.references_sql(d) {
                s.push_str(&format!(" {references}"));
            }
        }
        s
    }

    fn references_sql(&self, d: Dialect) -> Option<String> {
        let (table, column) = self.references.as_ref()?;
        let mut s = format!("REFERENCES {} ({})", d.quote_ident(table), d.quote_ident(column));
        if let Some(action) = &self.on_delete {
            s.push_str(&format!(" ON DELETE {action}"));
        }
        Some(s)
    }

    /// The foreign key as its own part of a statement (not on SQLite).
    fn foreign_key(&self, d: Dialect) -> Option<String> {
        let references = self.references_sql(d).filter(|_| d != Dialect::Sqlite)?;
        Some(format!("FOREIGN KEY ({}) {references}", d.quote_ident(&self.name)))
    }
}

/// English plural for table names (`category` → `categories`).
fn plural(s: &str) -> String {
    if s.ends_with('y') && !s.ends_with("ay") && !s.ends_with("ey") && !s.ends_with("oy") && !s.ends_with("uy") {
        format!("{}ies", &s[..s.len() - 1])
    } else if s.ends_with('s') || s.ends_with('x') || s.ends_with("ch") || s.ends_with("sh") {
        format!("{s}es")
    } else {
        format!("{s}s")
    }
}

/// The columns of a table being created or altered.
#[derive(Debug, Default)]
pub struct Blueprint {
    columns: Vec<ColumnDef>,
    drops: Vec<String>,
    indexes: Vec<(Vec<String>, bool)>,
}

macro_rules! col_fns {
    ($($(#[$m:meta])* $name:ident => $ty:expr),* $(,)?) => {
        $(
            $(#[$m])*
            pub fn $name(&mut self, name: &str) -> &mut ColumnDef {
                self.push(ColumnDef::new(name, $ty))
            }
        )*
    };
}

impl Blueprint {
    fn push(&mut self, c: ColumnDef) -> &mut ColumnDef {
        self.columns.push(c);
        let i = self.columns.len() - 1;
        &mut self.columns[i]
    }

    /// Auto-incrementing `id` primary key.
    pub fn id(&mut self) -> &mut ColumnDef {
        self.push(ColumnDef::new("id", ColType::Id))
    }

    /// Exact decimal `DECIMAL(precision, scale)` (read back as text, e.g. `"19.99"`).
    pub fn decimal(&mut self, name: &str, precision: u8, scale: u8) -> &mut ColumnDef {
        self.push(ColumnDef::new(name, ColType::Decimal(precision, scale)))
    }

    /// `VARCHAR(n)`.
    pub fn string_len(&mut self, name: &str, len: u32) -> &mut ColumnDef {
        self.push(ColumnDef::new(name, ColType::String(len)))
    }

    col_fns! {
        /// `VARCHAR(255)`.
        string => ColType::String(255),
        /// `TEXT`.
        text => ColType::Text,
        /// `INTEGER`.
        integer => ColType::Integer,
        /// `BIGINT`.
        big_integer => ColType::BigInteger,
        /// Floating point.
        float => ColType::Float,
        /// `BOOLEAN`.
        boolean => ColType::Boolean,
        /// JSON stored as text.
        json => ColType::Json,
        /// RFC 3339 timestamp stored as text.
        timestamp => ColType::Timestamp,
        /// `YYYY-MM-DD` date stored as text.
        date => ColType::Date,
        /// UUID stored as text.
        uuid => ColType::Uuid,
        /// Binary data.
        binary => ColType::Binary,
        /// A `BIGINT` foreign key column.
        foreign_id => ColType::BigInteger,
    }

    /// Nullable `created_at` and `updated_at`.
    pub fn timestamps(&mut self) {
        self.timestamp("created_at").nullable();
        self.timestamp("updated_at").nullable();
    }

    /// Nullable `deleted_at` for soft deletes.
    pub fn soft_deletes(&mut self) {
        self.timestamp("deleted_at").nullable();
    }

    /// Index over several columns.
    pub fn index_on(&mut self, columns: &[&str]) {
        self.indexes.push((columns.iter().map(|c| c.to_string()).collect(), false));
    }

    /// Unique index over several columns.
    pub fn unique_on(&mut self, columns: &[&str]) {
        self.indexes.push((columns.iter().map(|c| c.to_string()).collect(), true));
    }

    /// Drop a column (in `Schema::alter`).
    pub fn drop_column(&mut self, name: &str) {
        self.drops.push(name.to_string());
    }
}

/// Collects DDL statements for a dialect.
#[derive(Debug)]
pub struct Schema {
    dialect: Dialect,
    statements: Vec<String>,
    /// The columns dropped on MySQL: which statement does it, table and column.
    drops: Vec<(usize, String, String)>,
}

impl Schema {
    /// A schema builder for a dialect.
    pub fn new(dialect: Dialect) -> Self {
        Self { dialect, statements: Vec::new(), drops: Vec::new() }
    }

    /// The dialect.
    pub fn dialect(&self) -> Dialect {
        self.dialect
    }

    /// Generated statements.
    pub fn statements(&self) -> &[String] {
        &self.statements
    }

    /// The table and column that statement number `at` drops, when its foreign
    /// keys must be dropped first.
    pub(crate) fn dropped_by(&self, at: usize) -> Option<(&str, &str)> {
        self.drops.iter().find(|(n, ..)| *n == at).map(|(_, table, column)| (table.as_str(), column.as_str()))
    }

    /// Take the generated statements.
    pub fn into_statements(self) -> Vec<String> {
        self.statements
    }

    fn index_statements(&mut self, table: &str, bp: &Blueprint) {
        let d = self.dialect;
        let mut idx: Vec<(Vec<String>, bool)> =
            bp.columns.iter().filter(|c| c.index).map(|c| (vec![c.name.clone()], false)).collect();
        idx.extend(bp.indexes.iter().cloned());
        for (cols, unique) in idx {
            let name = format!("{table}_{}_{}", cols.join("_"), if unique { "unique" } else { "index" });
            let cols_sql: Vec<String> = cols.iter().map(|c| d.quote_ident(c)).collect();
            self.statements.push(format!(
                "CREATE {}INDEX {} ON {} ({})",
                if unique { "UNIQUE " } else { "" },
                d.quote_ident(&name),
                d.quote_ident(table),
                cols_sql.join(", ")
            ));
        }
    }

    /// `CREATE TABLE`.
    pub fn create(&mut self, table: &str, f: impl FnOnce(&mut Blueprint)) {
        let d = self.dialect;
        let mut bp = Blueprint::default();
        f(&mut bp);
        let mut parts: Vec<String> = bp.columns.iter().map(|c| c.sql(d)).collect();
        parts.extend(bp.columns.iter().filter_map(|c| c.foreign_key(d)));
        self.statements.push(format!("CREATE TABLE {} ({})", d.quote_ident(table), parts.join(", ")));
        self.index_statements(table, &bp);
    }

    /// Add / drop columns on an existing table.
    ///
    /// SQLite cannot add a required column without a default, so there such a
    /// column allows `NULL`: give it a `.default(..)`.
    pub fn alter(&mut self, table: &str, f: impl FnOnce(&mut Blueprint)) {
        let d = self.dialect;
        let mut bp = Blueprint::default();
        f(&mut bp);
        for c in &mut bp.columns {
            if d == Dialect::Sqlite {
                if !c.nullable && c.default.is_none() && c.ty != ColType::Id {
                    c.nullable = true;
                    tracing::warn!("SQLite can't add the required column `{table}.{}`, so it allows NULL: give it a `.default(..)` or `.nullable()`", c.name);
                }
                // Nor a unique one, but an index does the same.
                if std::mem::take(&mut c.unique) {
                    bp.indexes.push((vec![c.name.clone()], true));
                }
            }
            let mut sql = format!("ALTER TABLE {} ADD COLUMN {}", d.quote_ident(table), c.sql(d));
            if let Some(key) = c.foreign_key(d) {
                sql.push_str(&format!(", ADD {key}"));
            }
            self.statements.push(sql);
        }
        for name in &bp.drops {
            match d {
                // SQLite refuses to drop a column that has an index.
                Dialect::Sqlite => {
                    for kind in ["index", "unique"] {
                        self.statements.push(format!("DROP INDEX IF EXISTS {}", d.quote_ident(&format!("{table}_{name}_{kind}"))));
                    }
                }
                Dialect::MySql => self.drops.push((self.statements.len(), table.to_string(), name.clone())),
                Dialect::Postgres => {}
            }
            self.statements.push(format!("ALTER TABLE {} DROP COLUMN {}", d.quote_ident(table), d.quote_ident(name)));
        }
        self.index_statements(table, &bp);
    }

    /// `DROP TABLE`.
    pub fn drop(&mut self, table: &str) {
        self.statements.push(format!("DROP TABLE {}", self.dialect.quote_ident(table)));
    }

    /// `DROP TABLE IF EXISTS`.
    pub fn drop_if_exists(&mut self, table: &str) {
        self.statements.push(format!("DROP TABLE IF EXISTS {}", self.dialect.quote_ident(table)));
    }

    /// Rename a table.
    pub fn rename(&mut self, from: &str, to: &str) {
        let d = self.dialect;
        self.statements.push(match d {
            Dialect::MySql => format!("RENAME TABLE {} TO {}", d.quote_ident(from), d.quote_ident(to)),
            _ => format!("ALTER TABLE {} RENAME TO {}", d.quote_ident(from), d.quote_ident(to)),
        });
    }

    /// Create the full-text search index for `columns` (see [`crate::search`]):
    /// a GIN index on PostgreSQL, a `FULLTEXT` index on MySQL, and an FTS5
    /// table with sync triggers on SQLite (keyed by the integer `id` column).
    ///
    /// # Panics
    /// If `columns` is empty or a name is not a plain identifier.
    pub fn search_index(&mut self, table: &str, columns: &[&str]) {
        self.search_index_by_key(table, "id", columns);
    }

    /// [`search_index`](Self::search_index) for a table whose integer key is not `id`.
    ///
    /// # Panics
    /// If `columns` is empty or a name is not a plain identifier.
    pub fn search_index_by_key(&mut self, table: &str, key: &str, columns: &[&str]) {
        match crate::search::index_statements(self.dialect, table, key, columns) {
            Ok(stmts) => self.statements.extend(stmts),
            Err(e) => panic!("{e}"),
        }
    }

    /// Remove what [`search_index`](Self::search_index) created.
    pub fn drop_search_index(&mut self, table: &str) {
        self.statements.extend(crate::search::drop_index_statements(self.dialect, table));
    }

    /// A raw statement.
    pub fn raw(&mut self, sql: impl Into<String>) {
        self.statements.push(sql.into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mistyped_delete_action_is_not_dropped() {
        let mut s = Schema::new(Dialect::Sqlite);
        s.create("posts", |t| {
            t.foreign_id("user_id").references("users", "id").on_delete("cascde");
        });
        assert!(s.statements()[0].contains("ON DELETE CASCDE"));
    }

    #[test]
    fn mysql_files_can_be_large() {
        let mut s = Schema::new(Dialect::MySql);
        s.create("files", |t| {
            t.binary("data");
        });
        assert!(s.statements()[0].contains("LONGBLOB"));
    }

    #[test]
    fn a_foreign_key_can_be_added_to_a_table() {
        let added = |d| {
            let mut s = Schema::new(d);
            s.alter("posts", |t| {
                t.foreign_id("user_id").nullable().constrained().cascade_on_delete();
            });
            s.into_statements()
        };
        assert_eq!(
            added(Dialect::Postgres),
            [r#"ALTER TABLE "posts" ADD COLUMN "user_id" BIGINT NULL, ADD FOREIGN KEY ("user_id") REFERENCES "users" ("id") ON DELETE CASCADE"#]
        );
        assert!(added(Dialect::MySql)[0].contains("ADD FOREIGN KEY (`user_id`) REFERENCES `users` (`id`) ON DELETE CASCADE"));
        assert_eq!(added(Dialect::Sqlite), [r#"ALTER TABLE "posts" ADD COLUMN "user_id" INTEGER NULL REFERENCES "users" ("id") ON DELETE CASCADE"#]);
    }

    #[test]
    fn create_table_all_dialects() {
        for d in [Dialect::Postgres, Dialect::MySql, Dialect::Sqlite] {
            let mut s = Schema::new(d);
            s.create("posts", |t| {
                t.id();
                t.string("title").index();
                t.boolean("published").default(false);
                t.foreign_id("user_id").references("users", "id").on_delete("cascade");
                t.timestamps();
            });
            let st = s.statements();
            assert_eq!(st.len(), 2, "{d:?}");
            assert!(st[0].contains("REFERENCES"));
            assert!(st[1].starts_with("CREATE INDEX"));
        }
        let mut s = Schema::new(Dialect::Sqlite);
        s.create("t", |t| {
            t.id();
            t.string("email").unique();
        });
        assert_eq!(
            s.statements()[0],
            r#"CREATE TABLE "t" ("id" INTEGER PRIMARY KEY AUTOINCREMENT, "email" VARCHAR(255) NOT NULL UNIQUE)"#
        );
    }
}
