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
//! RFC 3339 strings ([`crate::model::now`]) and read back the same way. MySQL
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
        let a = action.to_ascii_uppercase();
        if matches!(a.as_str(), "CASCADE" | "SET NULL" | "RESTRICT" | "NO ACTION" | "SET DEFAULT") {
            self.on_delete = Some(a);
        }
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
        s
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
}

impl Schema {
    /// A schema builder for a dialect.
    pub fn new(dialect: Dialect) -> Self {
        Self { dialect, statements: Vec::new() }
    }

    /// The dialect.
    pub fn dialect(&self) -> Dialect {
        self.dialect
    }

    /// Generated statements.
    pub fn statements(&self) -> &[String] {
        &self.statements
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
        for c in &bp.columns {
            if let Some((t, col)) = &c.references {
                let mut fk = format!(
                    "FOREIGN KEY ({}) REFERENCES {} ({})",
                    d.quote_ident(&c.name),
                    d.quote_ident(t),
                    d.quote_ident(col)
                );
                if let Some(a) = &c.on_delete {
                    fk.push_str(&format!(" ON DELETE {a}"));
                }
                parts.push(fk);
            }
        }
        self.statements.push(format!("CREATE TABLE {} ({})", d.quote_ident(table), parts.join(", ")));
        self.index_statements(table, &bp);
    }

    /// Add / drop columns on an existing table.
    pub fn alter(&mut self, table: &str, f: impl FnOnce(&mut Blueprint)) {
        let d = self.dialect;
        let mut bp = Blueprint::default();
        f(&mut bp);
        for c in &bp.columns {
            let mut sql = c.sql(d);
            if d == Dialect::Sqlite && !c.nullable && c.default.is_none() {
                // SQLite cannot add NOT NULL columns without a default.
                sql = sql.replace(" NOT NULL", " NULL");
            }
            self.statements.push(format!("ALTER TABLE {} ADD COLUMN {sql}", d.quote_ident(table)));
        }
        for name in &bp.drops {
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
            assert!(st[0].contains("FOREIGN KEY"));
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
