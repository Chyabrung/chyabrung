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
    primary: bool,
    change: bool,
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
            primary: false,
            change: false,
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
    /// Make this column the primary key, instead of `id()`:
    /// `table.uuid("id").primary()`.
    pub fn primary(&mut self) -> &mut Self {
        self.primary = true;
        self
    }
    /// In [`Schema::alter`]: give a column the table already has this type,
    /// `nullable()` and `default(..)`. Its rows and indexes stay, and its
    /// foreign key too, unless you write another one.
    ///
    /// ```ignore
    /// schema.alter("posts", |table| {
    ///     table.text("title").nullable().change();
    /// });
    /// ```
    pub fn change(&mut self) -> &mut Self {
        self.change = true;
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

    fn type_sql(&self, d: Dialect) -> String {
        match (&self.ty, d) {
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
        }
    }

    fn sql(&self, d: Dialect) -> String {
        let mut s = format!("{} {}", d.quote_ident(&self.name), self.type_sql(d));
        if self.ty != ColType::Id {
            s.push_str(if self.nullable { " NULL" } else { " NOT NULL" });
        }
        if let Some(v) = &self.default {
            // MySQL takes a default for these only as an expression.
            let long = matches!(self.ty, ColType::Text | ColType::Json | ColType::Binary);
            s.push_str(&if d == Dialect::MySql && long { format!(" DEFAULT ({})", d.literal(v)) } else { format!(" DEFAULT {}", d.literal(v)) });
        }
        if self.primary && self.ty != ColType::Id {
            s.push_str(" PRIMARY KEY");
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

fn primary_key(d: Dialect, columns: &[String]) -> String {
    let columns: Vec<String> = columns.iter().map(|c| d.quote_ident(c)).collect();
    format!("PRIMARY KEY ({})", columns.join(", "))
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
    renames: Vec<(String, String)>,
    primary: Vec<String>,
    indexes: Vec<(Vec<String>, bool)>,
    dropped_indexes: Vec<(Vec<String>, bool)>,
    dropped_keys: Vec<String>,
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

    /// The primary key of a table without `id()`, over one or more columns:
    /// `table.primary(&["user_id", "role_id"])`.
    pub fn primary(&mut self, columns: &[&str]) {
        self.primary = columns.iter().map(|c| c.to_string()).collect();
    }

    /// Rename a column (in `Schema::alter`). This happens before the other changes.
    pub fn rename_column(&mut self, from: &str, to: &str) {
        self.renames.push((from.to_string(), to.to_string()));
    }

    /// Drop a column (in `Schema::alter`).
    pub fn drop_column(&mut self, name: &str) {
        self.drops.push(name.to_string());
    }

    /// Drop the index over these columns (in `Schema::alter`), made with
    /// `.index()` or `index_on`: `table.drop_index(&["title"])`.
    pub fn drop_index(&mut self, columns: &[&str]) {
        self.dropped_indexes.push((columns.iter().map(|c| c.to_string()).collect(), false));
    }

    /// Drop the unique rule over these columns (in `Schema::alter`), made with
    /// `.unique()` or `unique_on`: `table.drop_unique(&["slug"])`.
    pub fn drop_unique(&mut self, columns: &[&str]) {
        self.dropped_indexes.push((columns.iter().map(|c| c.to_string()).collect(), true));
    }

    /// Drop the foreign key of a column (in `Schema::alter`). The column
    /// stays: `table.drop_foreign("user_id")`.
    pub fn drop_foreign(&mut self, column: &str) {
        self.dropped_keys.push(column.to_string());
    }
}

/// The name of an index. PostgreSQL allows 63 characters and MySQL 64, so the
/// end of a longer one becomes a short hash.
pub(crate) fn index_name(table: &str, columns: &[String], unique: bool) -> String {
    use sha2::{Digest, Sha256};
    let name = format!("{table}_{}_{}", columns.join("_"), if unique { "unique" } else { "index" });
    if name.len() <= 63 {
        return name;
    }
    let mut end = 54;
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}_{}", &name[..end], &hex::encode(Sha256::digest(&name))[..8])
}

/// What the migrator does around a statement, because it depends on what is
/// in the database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Step {
    /// Before: drop the foreign keys of the column. With `alone`, only those
    /// of this column by itself, not those over several columns.
    DropForeignKeys { table: String, column: String, alone: bool },
    /// Instead: drop the foreign key of the column, and keep the column.
    DropForeign { table: String, column: String },
    /// Instead: drop the index over these columns, whatever its name is.
    DropIndex { table: String, columns: Vec<String>, unique: bool },
    /// With: give the new column the foreign key of `column`, which it replaces (SQLite).
    KeepForeignKey { table: String, column: String },
    /// After: the table or one of its columns has another name, so its
    /// indexes get the name that goes with it.
    RenameIndexes { table: String, old_table: String, column: Option<(String, String)> },
    /// Before: drop the indexes of the column, which SQLite does not do itself.
    DropIndexes { table: String, column: String },
    /// After: make the dropped indexes again.
    RestoreIndexes,
}

/// Collects DDL statements for a dialect.
#[derive(Debug)]
pub struct Schema {
    dialect: Dialect,
    statements: Vec<String>,
    /// By the number of the statement.
    steps: Vec<(usize, Step)>,
}

impl Schema {
    /// A schema builder for a dialect.
    pub fn new(dialect: Dialect) -> Self {
        Self { dialect, statements: Vec::new(), steps: Vec::new() }
    }

    /// The dialect.
    pub fn dialect(&self) -> Dialect {
        self.dialect
    }

    /// Generated statements.
    pub fn statements(&self) -> &[String] {
        &self.statements
    }

    /// The step around statement number `at`.
    pub(crate) fn step(&self, at: usize) -> Option<&Step> {
        self.steps.iter().find(|(n, _)| *n == at).map(|(_, step)| step)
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
            let name = index_name(table, &cols, unique);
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
        for c in &mut bp.columns {
            // SQLite can't drop or change a column that was made UNIQUE, but one with an index.
            if d == Dialect::Sqlite && std::mem::take(&mut c.unique) {
                bp.indexes.push((vec![c.name.clone()], true));
            }
        }
        let mut parts: Vec<String> = bp.columns.iter().map(|c| c.sql(d)).collect();
        if !bp.primary.is_empty() {
            parts.push(primary_key(d, &bp.primary));
        }
        parts.extend(bp.columns.iter().filter_map(|c| c.foreign_key(d)));
        self.statements.push(format!("CREATE TABLE {} ({})", d.quote_ident(table), parts.join(", ")));
        self.index_statements(table, &bp);
    }

    /// Add, change, rename and drop columns of an existing table.
    ///
    /// SQLite cannot add a required column without a default, so there such a
    /// column allows `NULL`: give it a `.default(..)`.
    pub fn alter(&mut self, table: &str, f: impl FnOnce(&mut Blueprint)) {
        let d = self.dialect;
        let mut bp = Blueprint::default();
        f(&mut bp);
        let on = d.quote_ident(table);
        for (from, to) in &bp.renames {
            self.step_here(Step::RenameIndexes { table: table.to_string(), old_table: table.to_string(), column: Some((from.clone(), to.clone())) });
            self.statements.push(format!("ALTER TABLE {on} RENAME COLUMN {} TO {}", d.quote_ident(from), d.quote_ident(to)));
        }
        for column in &bp.dropped_keys {
            self.step_here(Step::DropForeign { table: table.to_string(), column: column.clone() });
            let key = d.quote_ident(&format!("{table}_{column}_fkey"));
            self.statements.push(format!("ALTER TABLE {on} DROP {} {key}", if d == Dialect::MySql { "FOREIGN KEY" } else { "CONSTRAINT" }));
        }
        for (columns, unique) in &bp.dropped_indexes {
            self.step_here(Step::DropIndex { table: table.to_string(), columns: columns.clone(), unique: *unique });
            let name = d.quote_ident(&index_name(table, columns, *unique));
            self.statements.push(if d == Dialect::MySql { format!("DROP INDEX {name} ON {on}") } else { format!("DROP INDEX {name}") });
        }
        // A column that is dropped and added again is another column with the same name.
        let (first, last): (Vec<_>, Vec<_>) = bp.drops.iter().cloned().partition(|name| bp.columns.iter().any(|c| !c.change && c.name == *name));
        self.drop_columns(table, &first);
        for c in &mut bp.columns {
            if c.change && std::mem::take(&mut c.unique) {
                bp.indexes.push((vec![c.name.clone()], true));
            }
            if d == Dialect::Sqlite {
                if !c.nullable && c.default.is_none() && c.ty != ColType::Id {
                    c.nullable = true;
                    tracing::warn!("SQLite can't make the column `{table}.{}` required here, so it allows NULL: give it a `.default(..)` or `.nullable()`", c.name);
                }
                // Nor a unique one, but an index does the same.
                if std::mem::take(&mut c.unique) {
                    bp.indexes.push((vec![c.name.clone()], true));
                }
            }
            if c.change {
                self.change_column(table, c);
                continue;
            }
            let mut sql = format!("ALTER TABLE {on} ADD COLUMN {}", c.sql(d));
            if let Some(key) = c.foreign_key(d) {
                sql.push_str(&format!(", ADD {key}"));
            }
            self.statements.push(sql);
        }
        self.drop_columns(table, &last);
        if !bp.primary.is_empty() {
            self.statements.push(format!("ALTER TABLE {on} ADD {}", primary_key(d, &bp.primary)));
        }
        self.index_statements(table, &bp);
    }

    fn drop_columns(&mut self, table: &str, names: &[String]) {
        let d = self.dialect;
        for name in names {
            match d {
                Dialect::Sqlite => self.step_here(Step::DropIndexes { table: table.to_string(), column: name.clone() }),
                Dialect::MySql => self.step_here(Step::DropForeignKeys { table: table.to_string(), column: name.clone(), alone: false }),
                Dialect::Postgres => {}
            }
            self.statements.push(format!("ALTER TABLE {} DROP COLUMN {}", d.quote_ident(table), d.quote_ident(name)));
        }
    }

    /// The step belongs to the next statement.
    fn step_here(&mut self, step: Step) {
        self.steps.push((self.statements.len(), step));
    }

    fn change_column(&mut self, table: &str, c: &ColumnDef) {
        let d = self.dialect;
        let (on, name) = (d.quote_ident(table), d.quote_ident(&c.name));
        let key = c.foreign_key(d).map(|key| format!(", ADD {key}")).unwrap_or_default();
        if !key.is_empty() {
            // The new key takes the place of the old one.
            self.step_here(Step::DropForeignKeys { table: table.to_string(), column: c.name.clone(), alone: true });
        }
        match d {
            Dialect::MySql => self.statements.push(format!("ALTER TABLE {on} MODIFY COLUMN {}{key}", c.sql(d))),
            Dialect::Postgres => {
                let ty = c.type_sql(d);
                let null = if c.nullable { "DROP NOT NULL" } else { "SET NOT NULL" };
                let default = c.default.as_ref().map(|v| format!(", ALTER COLUMN {name} SET DEFAULT {}", d.literal(v))).unwrap_or_default();
                // The old default may not fit the new type.
                self.statements.push(format!(
                    "ALTER TABLE {on} ALTER COLUMN {name} DROP DEFAULT, ALTER COLUMN {name} TYPE {ty} USING {name}::{ty}, ALTER COLUMN {name} {null}{default}{key}"
                ));
            }
            // SQLite can't change a column: a new one takes its place.
            Dialect::Sqlite => {
                let new = ColumnDef { name: format!("chy_new_{}", c.name), ..c.clone() };
                let temporary = d.quote_ident(&new.name);
                if c.references.is_none() {
                    self.step_here(Step::KeepForeignKey { table: table.to_string(), column: c.name.clone() });
                }
                self.statements.push(format!("ALTER TABLE {on} ADD COLUMN {}", new.sql(d)));
                self.statements.push(format!("UPDATE {on} SET {temporary} = {name}"));
                self.step_here(Step::DropIndexes { table: table.to_string(), column: c.name.clone() });
                self.statements.push(format!("ALTER TABLE {on} DROP COLUMN {name}"));
                self.step_here(Step::RestoreIndexes);
                self.statements.push(format!("ALTER TABLE {on} RENAME COLUMN {temporary} TO {name}"));
            }
        }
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
        self.step_here(Step::RenameIndexes { table: to.to_string(), old_table: from.to_string(), column: None });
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
    fn mysql_gets_defaults_of_long_columns_as_expressions() {
        let made = |d| {
            let mut s = Schema::new(d);
            s.create("t", |t| {
                t.text("body").default("it's");
                t.json("meta").default("{}");
                t.string("name").default("x");
            });
            s.into_statements().remove(0)
        };
        let sql = made(Dialect::MySql);
        assert!(sql.contains("DEFAULT ('it''s')") && sql.contains("DEFAULT ('{}')") && sql.contains("DEFAULT 'x'"), "{sql}");
        assert!(!made(Dialect::Postgres).contains("DEFAULT ("));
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
            r#"CREATE TABLE "t" ("id" INTEGER PRIMARY KEY AUTOINCREMENT, "email" VARCHAR(255) NOT NULL)"#
        );
        assert_eq!(s.statements()[1], r#"CREATE UNIQUE INDEX "t_email_unique" ON "t" ("email")"#);
    }

    #[test]
    fn long_index_names_fit_every_database() {
        let columns = |last: &str| vec!["organization_identifier".to_string(), "subscription_identifier".into(), last.into()];
        let (a, b) = (index_name("subscription_items", &columns("starts_at"), true), index_name("subscription_items", &columns("ends_at"), true));
        assert!(a.len() == 63 && b.len() == 63 && a != b, "{a} {b}");
        assert_eq!(index_name("posts", &["slug".into()], true), "posts_slug_unique");
    }
}
