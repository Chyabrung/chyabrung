//! The fluent query builder.

use crate::db::{row_err, ColumnTypes, Db};
use crate::de::{from_row, row_to_json};
use crate::dialect::{valid_operator, Dialect};
use crate::value::Value;
use chyabrung_core::{Error, Result};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::future::Future;
use std::sync::Arc;

#[derive(Debug, Clone)]
enum Clause {
    Basic { or: bool, column: String, op: &'static str, value: Value },
    In { or: bool, column: String, values: Vec<Value>, not: bool },
    Null { or: bool, column: String, not: bool },
    Raw { or: bool, sql: String, binds: Vec<Value> },
    Column { or: bool, a: String, op: &'static str, b: String },
    Between { or: bool, column: String, low: Value, high: Value, not: bool },
    Group { or: bool, clauses: Vec<Clause> },
    Exists { or: bool, not: bool, sub: Box<QueryBuilder> },
    InSub { or: bool, column: String, not: bool, sub: Box<QueryBuilder> },
}

impl Clause {
    fn is_or(&self) -> bool {
        match self {
            Clause::Basic { or, .. }
            | Clause::In { or, .. }
            | Clause::Null { or, .. }
            | Clause::Raw { or, .. }
            | Clause::Column { or, .. }
            | Clause::Between { or, .. }
            | Clause::Group { or, .. }
            | Clause::Exists { or, .. }
            | Clause::InSub { or, .. } => *or,
        }
    }
}

/// Whether one of these conditions, side by side, is joined with `OR`.
fn has_or(clauses: &[Clause]) -> bool {
    clauses.iter().skip(1).any(Clause::is_or)
}

/// Whether two names are one column to the database: it reads ` team_id`,
/// `TEAM_ID` and `teams.team_id` as `team_id`.
fn same_column(a: &str, b: &str) -> bool {
    fn bare(name: &str) -> String {
        let name = name.trim().rsplit('.').next().unwrap_or(name).trim().to_lowercase();
        // Some letters have no lower case of their own: `İ` and `ſ` are `i` and `s` to MySQL.
        name.replace('\u{307}', "").to_uppercase().to_lowercase()
    }
    a == b || bare(a) == bare(b)
}

/// The values of a row to insert, `None` for a column it leaves out.
type Cells = Vec<Option<Value>>;

/// Whether every digit of `f` fits in a `DECIMAL(65,30)`.
fn fits_decimal(f: f64) -> bool {
    let text = f.abs().to_string();
    let (whole, part) = text.split_once('.').unwrap_or((&text, ""));
    f.is_finite() && whole.len() <= 35 && part.len() <= 30
}

/// Whether the database said that a key like `abc` can't be in a column of
/// numbers or UUIDs, so that no row has it.
pub(crate) fn no_such_key(e: &Error) -> bool {
    matches!(e.downcast_ref::<sqlx::Error>(), Some(sqlx::Error::Database(d)) if matches!(d.code().as_deref(), Some("22P02" | "22003" | "22021")))
}

/// The highest `LIMIT` and `OFFSET` that every database takes.
const MOST_ROWS: u64 = i64::MAX as u64;

/// Rows before `page`, for any page number a visitor asks for.
fn page_offset(page: u64, per_page: u64) -> u64 {
    page.saturating_sub(1).saturating_mul(per_page).min(MOST_ROWS)
}

#[derive(Debug, Clone)]
enum Order {
    Column(String, bool),
    Raw(String),
    /// Raw expression with `?` bindings (e.g. a search rank).
    RawBind(String, Vec<Value>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lock {
    Update,
    UpdateSkipLocked,
    Share,
}

/// SQL text with collected bindings.
#[derive(Debug, Clone)]
pub struct Sql {
    /// The SQL text in the target dialect.
    pub text: String,
    /// Bound values in order.
    pub binds: Vec<Value>,
    dialect: Dialect,
    types: Option<Arc<ColumnTypes>>,
}

/// Postgres types that never need a cast for the values we bind.
const NATIVE_PG: &[&str] = &["int2", "int4", "int8", "float4", "float8", "bool", "text", "varchar", "bpchar", "name", "bytea"];

/// The ones among them that hold text. Text for the others is cast, so `"5"`
/// works for a number.
const TEXT_PG: &[&str] = &["text", "varchar", "bpchar", "name", "bytea"];

/// A list with more values than this is sent as one value: a statement can
/// only bind so many (see [`Dialect::max_binds`]).
const LONG_LIST: usize = 1000;

/// A list as a Postgres array literal. Each element of a `json` array is JSON
/// itself; elsewhere a list inside the list is one more dimension.
fn pg_array_literal(items: &[serde_json::Value], json: bool) -> String {
    let quoted = |s: &str| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""));
    let parts: Vec<String> = items
        .iter()
        .map(|v| match v {
            serde_json::Value::Null => "NULL".to_string(),
            other if json => quoted(&other.to_string()),
            serde_json::Value::String(s) => quoted(s),
            serde_json::Value::Array(inner) => pg_array_literal(inner, json),
            serde_json::Value::Object(_) => quoted(&v.to_string()),
            other => other.to_string(),
        })
        .collect();
    format!("{{{}}}", parts.join(","))
}

/// The list in a value, also when it is written as JSON text.
fn list_in(v: &Value) -> Option<Vec<serde_json::Value>> {
    match v {
        Value::Json(serde_json::Value::Array(items)) => Some(items.clone()),
        Value::Text(s) if s.trim_start().starts_with('[') => serde_json::from_str(s).ok(),
        _ => None,
    }
}

impl Sql {
    fn new(dialect: Dialect, types: Option<Arc<ColumnTypes>>) -> Self {
        Self { text: String::new(), binds: Vec::new(), dialect, types }
    }
    fn push(&mut self, s: &str) {
        self.text.push_str(s);
    }
    fn bind(&mut self, v: Value) {
        self.binds.push(v);
        let p = self.dialect.placeholder(self.binds.len());
        self.text.push_str(&p);
    }
    /// Bind a value destined for (or compared with) `column`. On Postgres the
    /// placeholder is cast to the column's type when needed, so text works
    /// for `TIMESTAMPTZ`, `UUID`, `JSONB`, `NUMERIC`, enums and arrays.
    fn bind_for(&mut self, table: &str, column: &str, v: Value) {
        let udt = self.pg_type(table, column);
        let v = match (v, udt.as_deref()) {
            // As a float it keeps 15 digits, and a comparison can't use the index.
            (Value::Float(f), Some("numeric")) if f.is_finite() => Value::Text(f.to_string()),
            (v @ (Value::Int(_) | Value::Float(_) | Value::Bool(_)), Some("json" | "jsonb")) => Value::Json(v.to_json()),
            (v, Some(udt)) if udt.starts_with('_') => match list_in(&v) {
                Some(items) => Value::Text(pg_array_literal(&items, matches!(udt, "_json" | "_jsonb"))),
                None => v,
            },
            (v, _) => v,
        };
        let is_text = matches!(v, Value::Text(_) | Value::Json(_));
        let needs_cast = is_text || v.is_null();
        match udt {
            Some(udt) if !NATIVE_PG.contains(&udt.as_str()) || needs_cast && !(is_text && TEXT_PG.contains(&udt.as_str())) => {
                self.bind(v);
                if needs_cast {
                    self.text.push_str(&format!("::\"{}\"", udt.replace('"', "")));
                }
            }
            _ => self.bind(v),
        }
    }
    /// The values inside `IN (...)`.
    fn bind_list(&mut self, table: &str, column: &str, values: &[Value]) {
        let ints = values.iter().all(|v| matches!(v, Value::Int(_)));
        let texts = values.iter().all(|v| matches!(v, Value::Text(_)));
        if values.len() > LONG_LIST && (ints || texts) {
            let json = || Value::Text(serde_json::to_string(values).unwrap_or_default());
            match self.dialect {
                Dialect::Sqlite => {
                    self.push("SELECT value FROM json_each(");
                    self.bind(json());
                    self.push(")");
                }
                Dialect::Postgres => {
                    let udt = self.pg_type(table, column).filter(|t| texts && !TEXT_PG.contains(&t.as_str()));
                    let udt = udt.unwrap_or_else(|| if ints { "int8" } else { "text" }.into());
                    self.push(&format!("SELECT value::\"{}\" FROM jsonb_array_elements_text(", udt.replace('"', "")));
                    self.bind(json());
                    self.push("::jsonb) AS list(value)");
                }
                Dialect::MySql => {
                    let all: Vec<String> = values.iter().map(|v| self.dialect.literal(v)).collect();
                    self.push(&all.join(", "));
                }
            }
            return;
        }
        for (i, v) in values.iter().enumerate() {
            if i > 0 {
                self.push(", ");
            }
            self.bind_for(table, column, v.clone());
        }
    }
    fn pg_type(&self, table: &str, column: &str) -> Option<String> {
        if self.dialect != Dialect::Postgres {
            return None;
        }
        let types = self.types.as_ref()?;
        let col = column.split_whitespace().next().unwrap_or(column);
        let (t, c) = match col.rsplit_once('.') {
            Some((t, c)) => (t, c),
            None => (table, col),
        };
        types.get(t).and_then(|m| m.get(c)).cloned()
    }
    /// Copy raw SQL, turning each `?` placeholder into a bound value.
    /// A `?` inside a quoted string (`'why?'`) or identifier (`"a?"`) stays as
    /// it is, and `??` writes a literal `?` (e.g. Postgres' JSONB `?` operator).
    fn push_raw_with_binds(&mut self, sql: &str, binds: &[Value]) {
        let mut it = binds.iter();
        let mut chars = sql.chars().peekable();
        let mut quote: Option<char> = None;
        while let Some(c) = chars.next() {
            match quote {
                Some(q) => {
                    self.text.push(c);
                    // A doubled quote (`'it''s'`) is an escaped quote, not the end.
                    if c == q {
                        if chars.peek() == Some(&q) {
                            self.text.push(q);
                            chars.next();
                        } else {
                            quote = None;
                        }
                    }
                }
                None => match c {
                    '\'' | '"' | '`' => {
                        quote = Some(c);
                        self.text.push(c);
                    }
                    '?' if chars.peek() == Some(&'?') => {
                        chars.next();
                        self.text.push('?');
                    }
                    '?' => match it.next() {
                        Some(v) => self.bind(v.clone()),
                        None => self.text.push('?'),
                    },
                    c => self.text.push(c),
                },
            }
        }
    }
}

/// A page of results.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Page<T> {
    /// Items on this page.
    pub data: Vec<T>,
    /// Total matching rows.
    pub total: i64,
    /// Page size.
    pub per_page: u64,
    /// Current page (1-based).
    pub current_page: u64,
    /// Last page number.
    pub last_page: u64,
}

impl<T: chyabrung_core::ToSchema> chyabrung_core::ToSchema for Page<T> {
    fn schema(c: &mut chyabrung_core::openapi::Components) -> serde_json::Value {
        let int = serde_json::json!({ "type": "integer", "format": "int64" });
        serde_json::json!({
            "type": "object",
            "description": "One page of results.",
            "properties": {
                "data": { "type": "array", "items": T::schema(c) },
                "total": int, "per_page": int, "current_page": int, "last_page": int,
            },
            "required": ["data", "total", "per_page", "current_page", "last_page"],
        })
    }
}

impl<T> Page<T> {
    /// Whether there is a next page.
    pub fn has_more(&self) -> bool {
        self.current_page < self.last_page
    }
    /// Map the items, keeping the paging info.
    pub fn map<U>(self, f: impl FnMut(T) -> U) -> Page<U> {
        Page {
            data: self.data.into_iter().map(f).collect(),
            total: self.total,
            per_page: self.per_page,
            current_page: self.current_page,
            last_page: self.last_page,
        }
    }
}

/// A fluent query on one table. Created with [`Db::table`].
///
/// ```no_run
/// # use chyabrung_db::Db;
/// # #[derive(serde::Deserialize)] struct User;
/// # async fn run(db: Db) -> chyabrung_core::Result<()> {
/// let admins: Vec<User> = db
///     .table("users")
///     .select(&["id", "name"])
///     .where_("role", "admin")
///     .where_group(|q| q.where_op("age", ">=", 18).or_where("verified", true))
///     .order_by_desc("created_at")
///     .limit(10)
///     .get()
///     .await?;
/// # Ok(()) }
/// ```
#[derive(Clone)]
pub struct QueryBuilder {
    db: Db,
    table: String,
    columns: Vec<String>,
    raw_selects: Vec<(String, Vec<Value>)>,
    /// Subqueries as columns, and whether only their existence is asked.
    sub_selects: Vec<(Box<QueryBuilder>, String, bool)>,
    distinct: bool,
    joins: Vec<(String, String, String, &'static str, String)>,
    wheres: Vec<Clause>,
    /// Conditions that no `or_where` can get around.
    always: Vec<Clause>,
    /// Columns every inserted row gets, and no write may change.
    fixed: Vec<(String, Value)>,
    groups: Vec<String>,
    havings: Vec<Clause>,
    orders: Vec<Order>,
    unions: Vec<(Box<QueryBuilder>, bool)>,
    limit: Option<u64>,
    offset: Option<u64>,
    lock: Option<Lock>,
    /// Columns of a model that hold bytes: JSON has only lists of numbers for them.
    bytes: &'static [&'static str],
    /// Columns of a model that hold any JSON, also a plain text or number.
    json: &'static [&'static str],
    /// With a join, `*` is only this table: what a model can read.
    own_columns: bool,
    error: Option<String>,
}

/// The values of a JSON object, by column.
pub(crate) fn values_of(row: serde_json::Map<String, serde_json::Value>, bytes: &[&str], json: &[&str]) -> Vec<(String, Value)> {
    let as_bytes = |v: &serde_json::Value| -> Option<Vec<u8>> {
        v.as_array()?.iter().map(|n| n.as_u64().and_then(|n| u8::try_from(n).ok())).collect()
    };
    row.into_iter()
        .map(|(column, v)| {
            if json.contains(&column.as_str()) && !v.is_null() {
                return (column, Value::Json(v));
            }
            let found = if bytes.contains(&column.as_str()) { as_bytes(&v) } else { None };
            (column, found.map(Value::Bytes).unwrap_or_else(|| Value::from_json(v)))
        })
        .collect()
}

impl std::fmt::Debug for QueryBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let sql = self.to_select_sql();
        f.debug_struct("QueryBuilder").field("sql", &sql.text).field("binds", &sql.binds).finish()
    }
}

impl QueryBuilder {
    pub(crate) fn new(db: Db, table: &str) -> Self {
        Self {
            db,
            table: table.to_string(),
            columns: Vec::new(),
            raw_selects: Vec::new(),
            sub_selects: Vec::new(),
            distinct: false,
            joins: Vec::new(),
            wheres: Vec::new(),
            always: Vec::new(),
            fixed: Vec::new(),
            groups: Vec::new(),
            havings: Vec::new(),
            orders: Vec::new(),
            unions: Vec::new(),
            limit: None,
            offset: None,
            lock: None,
            bytes: &[],
            json: &[],
            own_columns: false,
            error: None,
        }
    }

    fn d(&self) -> Dialect {
        self.db.dialect
    }

    /// The table name (without alias).
    pub fn table_name(&self) -> &str {
        self.table.split_whitespace().next().unwrap_or(&self.table)
    }

    /// What this query's columns are qualified with: the alias, or else the table.
    fn reference(&self) -> &str {
        self.table.split_whitespace().last().unwrap_or(&self.table)
    }

    /// A fresh builder on another table using the same connection.
    pub fn sub(&self, table: &str) -> QueryBuilder {
        QueryBuilder::new(self.db.clone(), table)
    }

    fn fail(&mut self, msg: String) {
        if self.error.is_none() {
            self.error = Some(msg);
        }
    }

    /// Mark the query invalid; it fails with `msg` when executed.
    pub(crate) fn dialect(&self) -> Dialect {
        self.db.dialect
    }

    pub(crate) fn with_error(mut self, msg: String) -> Self {
        self.fail(msg);
        self
    }

    fn absorb_error(&mut self, other: &QueryBuilder) {
        if let Some(e) = &other.error {
            self.fail(e.clone());
        }
    }

    // ---- selecting ----------------------------------------------------------

    /// Columns to select (default `*`).
    pub fn select(mut self, columns: &[&str]) -> Self {
        self.columns = columns.iter().map(|c| c.to_string()).collect();
        self
    }

    /// Add columns to the selection.
    pub fn add_select(mut self, columns: &[&str]) -> Self {
        self.columns.extend(columns.iter().map(|c| c.to_string()));
        self
    }

    /// Add a raw select expression with `?` bindings: `.select_raw("COUNT(*) AS n", [])`.
    pub fn select_raw(mut self, expr: &str, binds: impl IntoIterator<Item = Value>) -> Self {
        self.raw_selects.push((expr.to_string(), binds.into_iter().collect()));
        self
    }

    /// Select a subquery as a column: `.select_sub(db.table("posts").select_raw("COUNT(*)", []).where_column("posts.user_id", "=", "users.id"), "posts_count")`.
    pub fn select_sub(mut self, sub: QueryBuilder, alias: &str) -> Self {
        self.absorb_error(&sub);
        self.sub_selects.push((Box::new(sub), alias.to_string(), false));
        self
    }

    /// `SUM(column)` and such of this table, as the only column.
    pub(crate) fn select_aggregate(self, function: &str, column: &str) -> Self {
        let column = self.d().quote_ident(&format!("{}.{column}", self.reference()));
        let expr = if function == "SUM" { format!("COALESCE(SUM({column}), 0)") } else { format!("{function}({column})") };
        self.select_raw(&expr, [])
    }

    /// Whether `sub` finds a row, as the column `alias`.
    pub(crate) fn select_exists(mut self, sub: QueryBuilder, alias: &str) -> Self {
        self.absorb_error(&sub);
        self.sub_selects.push((Box::new(sub), alias.to_string(), true));
        self
    }

    /// `SELECT DISTINCT`.
    pub fn distinct(mut self) -> Self {
        self.distinct = true;
        self
    }

    // ---- where ----------------------------------------------------------------

    /// `WHERE column = value`.
    pub fn where_(self, column: &str, value: impl Into<Value>) -> Self {
        self.where_op(column, "=", value)
    }

    /// Alias of [`where_`](Self::where_).
    pub fn filter(self, column: &str, value: impl Into<Value>) -> Self {
        self.where_(column, value)
    }

    /// `WHERE column <op> value` (op: `=`, `!=`, `<`, `>`, `<=`, `>=`, `LIKE`, `NOT LIKE`, `ILIKE`).
    pub fn where_op(mut self, column: &str, op: &str, value: impl Into<Value>) -> Self {
        self.push_basic(false, column, op, value.into());
        self
    }

    /// `OR column = value`.
    pub fn or_where(self, column: &str, value: impl Into<Value>) -> Self {
        self.or_where_op(column, "=", value)
    }

    /// `OR column <op> value`.
    pub fn or_where_op(mut self, column: &str, op: &str, value: impl Into<Value>) -> Self {
        self.push_basic(true, column, op, value.into());
        self
    }

    fn push_basic(&mut self, or: bool, column: &str, op: &str, value: Value) {
        match valid_operator(op) {
            Some(op) => {
                if value.is_null() && (op == "=" || op == "<>") {
                    self.wheres.push(Clause::Null { or, column: column.into(), not: op == "<>" });
                } else {
                    self.wheres.push(Clause::Basic { or, column: column.into(), op, value });
                }
            }
            None => self.fail(format!("Invalid SQL operator `{op}`")),
        }
    }

    /// A parenthesized group of conditions: `WHERE a = 1 AND (b = 2 OR c = 3)`.
    ///
    /// ```no_run
    /// # use chyabrung_db::Db;
    /// # fn f(db: Db) {
    /// db.table("users").where_("active", true).where_group(|q| q.where_("role", "admin").or_where("role", "editor"));
    /// # }
    /// ```
    pub fn where_group(self, f: impl FnOnce(QueryBuilder) -> QueryBuilder) -> Self {
        self.push_group(false, f)
    }

    /// `OR (...)` group.
    pub fn or_where_group(self, f: impl FnOnce(QueryBuilder) -> QueryBuilder) -> Self {
        self.push_group(true, f)
    }

    fn push_group(mut self, or: bool, f: impl FnOnce(QueryBuilder) -> QueryBuilder) -> Self {
        let inner = f(self.sub(&self.table));
        self.absorb_error(&inner);
        let clauses = inner.conditions();
        if !clauses.is_empty() {
            self.wheres.push(Clause::Group { or, clauses });
        }
        self
    }

    /// Conditions that always apply, whatever `or_where` is added before or
    /// after: `WHERE (a = 1 OR b = 2) AND (always)`. Use it for rules about
    /// who may see a row.
    ///
    /// ```no_run
    /// # use chyabrung_db::Db;
    /// # fn f(db: Db) {
    /// db.table("posts").where_always(|q| q.where_("team_id", 7)).where_("title", "a").or_where("title", "b");
    /// # }
    /// ```
    pub fn where_always(mut self, f: impl FnOnce(QueryBuilder) -> QueryBuilder) -> Self {
        let inner = f(self.sub(&self.table));
        self.absorb_error(&inner);
        self.push_always(inner.conditions());
        self
    }

    /// Keep this query to the rows where `column` is `value`: reads, updates
    /// and deletes see only those rows, and inserted rows get the value.
    pub fn scoped_to(mut self, column: &str, value: impl Into<Value>) -> Self {
        let value = value.into();
        self.fixed.push((column.to_string(), value.clone()));
        // Joined tables may have the column too.
        let full = if self.table.contains(' ') { column.to_string() } else { format!("{}.{column}", self.table) };
        self.where_always(|q| q.where_(&full, value))
    }

    /// Run `f` on this query and make the conditions it adds permanent.
    pub(crate) fn apply_scope(mut self, f: impl FnOnce(QueryBuilder) -> QueryBuilder) -> Self {
        let own = std::mem::take(&mut self.wheres);
        let mut q = f(self);
        let added = std::mem::replace(&mut q.wheres, own);
        q.push_always(added);
        q
    }

    fn push_always(&mut self, clauses: Vec<Clause>) {
        // Also a first `or_where`: after other conditions its `OR` would count.
        if clauses.iter().any(Clause::is_or) {
            self.always.push(Clause::Group { or: false, clauses });
        } else {
            self.always.extend(clauses);
        }
    }

    /// Every condition of this query, with the permanent ones kept apart.
    fn conditions(&self) -> Vec<Clause> {
        let mut all = self.wheres.clone();
        if !self.always.is_empty() && has_or(&all) {
            all = vec![Clause::Group { or: false, clauses: all }];
        }
        all.extend(self.always.iter().cloned());
        all
    }

    /// Compare two columns: `.where_column("updated_at", ">", "created_at")`.
    pub fn where_column(mut self, a: &str, op: &str, b: &str) -> Self {
        match valid_operator(op) {
            Some(op) => self.wheres.push(Clause::Column { or: false, a: a.into(), op, b: b.into() }),
            None => self.fail(format!("Invalid SQL operator `{op}`")),
        }
        self
    }

    /// `OR` column comparison.
    pub fn or_where_column(mut self, a: &str, op: &str, b: &str) -> Self {
        match valid_operator(op) {
            Some(op) => self.wheres.push(Clause::Column { or: true, a: a.into(), op, b: b.into() }),
            None => self.fail(format!("Invalid SQL operator `{op}`")),
        }
        self
    }

    /// `WHERE column LIKE pattern`.
    pub fn where_like(self, column: &str, pattern: impl Into<String>) -> Self {
        self.where_op(column, "LIKE", pattern.into())
    }

    /// `WHERE column IN (...)`.
    pub fn where_in<V: Into<Value>>(mut self, column: &str, values: impl IntoIterator<Item = V>) -> Self {
        let values = values.into_iter().map(Into::into).collect();
        self.wheres.push(Clause::In { or: false, column: column.into(), values, not: false });
        self
    }

    /// `WHERE column NOT IN (...)`. A `NULL` in the list leaves out the rows
    /// where the column is `NULL`.
    pub fn where_not_in<V: Into<Value>>(mut self, column: &str, values: impl IntoIterator<Item = V>) -> Self {
        let all: Vec<Value> = values.into_iter().map(Into::into).collect();
        // For SQL, no value at all is outside a list with a `NULL` in it.
        let values: Vec<Value> = all.iter().filter(|v| !v.is_null()).cloned().collect();
        if values.is_empty() && !all.is_empty() {
            return self.where_not_null(column);
        }
        self.wheres.push(Clause::In { or: false, column: column.into(), values, not: true });
        self
    }

    /// `WHERE column BETWEEN low AND high`.
    pub fn where_between(mut self, column: &str, low: impl Into<Value>, high: impl Into<Value>) -> Self {
        self.wheres.push(Clause::Between { or: false, column: column.into(), low: low.into(), high: high.into(), not: false });
        self
    }

    /// `WHERE column NOT BETWEEN low AND high`.
    pub fn where_not_between(mut self, column: &str, low: impl Into<Value>, high: impl Into<Value>) -> Self {
        self.wheres.push(Clause::Between { or: false, column: column.into(), low: low.into(), high: high.into(), not: true });
        self
    }

    /// `WHERE column IS NULL`.
    pub fn where_null(mut self, column: &str) -> Self {
        self.wheres.push(Clause::Null { or: false, column: column.into(), not: false });
        self
    }

    /// `WHERE column IS NOT NULL`.
    pub fn where_not_null(mut self, column: &str) -> Self {
        self.wheres.push(Clause::Null { or: false, column: column.into(), not: true });
        self
    }

    /// A raw condition with `?` placeholders: `.where_raw("age > ? OR vip = ?", [18.into(), true.into()])`.
    pub fn where_raw(mut self, sql: &str, binds: impl IntoIterator<Item = Value>) -> Self {
        self.wheres.push(Clause::Raw { or: false, sql: sql.into(), binds: binds.into_iter().collect() });
        self
    }

    /// `OR` raw condition.
    pub fn or_where_raw(mut self, sql: &str, binds: impl IntoIterator<Item = Value>) -> Self {
        self.wheres.push(Clause::Raw { or: true, sql: sql.into(), binds: binds.into_iter().collect() });
        self
    }

    /// `WHERE EXISTS (subquery)`.
    pub fn where_exists(mut self, sub: QueryBuilder) -> Self {
        self.absorb_error(&sub);
        self.wheres.push(Clause::Exists { or: false, not: false, sub: Box::new(sub) });
        self
    }

    /// `WHERE NOT EXISTS (subquery)`.
    pub fn where_not_exists(mut self, sub: QueryBuilder) -> Self {
        self.absorb_error(&sub);
        self.wheres.push(Clause::Exists { or: false, not: true, sub: Box::new(sub) });
        self
    }

    /// `OR EXISTS (subquery)`.
    pub fn or_where_exists(mut self, sub: QueryBuilder) -> Self {
        self.absorb_error(&sub);
        self.wheres.push(Clause::Exists { or: true, not: false, sub: Box::new(sub) });
        self
    }

    /// `WHERE column IN (subquery)`.
    pub fn where_in_query(mut self, column: &str, sub: QueryBuilder) -> Self {
        self.absorb_error(&sub);
        self.wheres.push(Clause::InSub { or: false, column: column.into(), not: false, sub: Box::new(sub) });
        self
    }

    /// `WHERE column NOT IN (subquery)`.
    pub fn where_not_in_query(mut self, column: &str, sub: QueryBuilder) -> Self {
        self.absorb_error(&sub);
        self.wheres.push(Clause::InSub { or: false, column: column.into(), not: true, sub: Box::new(sub) });
        self
    }

    /// Apply `f` only when `condition` is true (handy for optional filters).
    pub fn when(self, condition: bool, f: impl FnOnce(QueryBuilder) -> QueryBuilder) -> Self {
        if condition {
            f(self)
        } else {
            self
        }
    }

    // ---- joins, grouping, ordering ---------------------------------------------

    /// `INNER JOIN other ON a <op> b`.
    pub fn join(mut self, table: &str, a: &str, op: &str, b: &str) -> Self {
        self.push_join("INNER", table, a, op, b);
        self
    }

    /// `LEFT JOIN other ON a <op> b`.
    pub fn left_join(mut self, table: &str, a: &str, op: &str, b: &str) -> Self {
        self.push_join("LEFT", table, a, op, b);
        self
    }

    /// `RIGHT JOIN other ON a <op> b` (not supported by older SQLite versions).
    pub fn right_join(mut self, table: &str, a: &str, op: &str, b: &str) -> Self {
        self.push_join("RIGHT", table, a, op, b);
        self
    }

    fn push_join(&mut self, kind: &str, table: &str, a: &str, op: &str, b: &str) {
        match valid_operator(op) {
            Some(op) => self.joins.push((kind.into(), table.into(), a.into(), op, b.into())),
            None => self.fail(format!("Invalid join operator `{op}`")),
        }
    }

    /// `GROUP BY`.
    pub fn group_by(mut self, column: &str) -> Self {
        self.groups.push(column.into());
        self
    }

    /// `HAVING expr <op> value`. `expr` may be a column or an aggregate like `COUNT(*)`.
    pub fn having(mut self, expr: &str, op: &str, value: impl Into<Value>) -> Self {
        match valid_operator(op) {
            Some(op) if expr.contains('(') => {
                self.havings.push(Clause::Raw { or: false, sql: format!("{expr} {op} ?"), binds: vec![value.into()] })
            }
            Some(op) => self.havings.push(Clause::Basic { or: false, column: expr.into(), op, value: value.into() }),
            None => self.fail(format!("Invalid SQL operator `{op}`")),
        }
        self
    }

    /// Raw `HAVING` condition with `?` bindings.
    pub fn having_raw(mut self, sql: &str, binds: impl IntoIterator<Item = Value>) -> Self {
        self.havings.push(Clause::Raw { or: false, sql: sql.into(), binds: binds.into_iter().collect() });
        self
    }

    /// `ORDER BY column ASC`.
    pub fn order_by(mut self, column: &str) -> Self {
        self.orders.push(Order::Column(column.into(), false));
        self
    }

    /// `ORDER BY column DESC`.
    pub fn order_by_desc(mut self, column: &str) -> Self {
        self.orders.push(Order::Column(column.into(), true));
        self
    }

    /// Sort by a column the visitor chose (e.g. `?sort=-created_at`), but
    /// only one listed in `allowed`. A leading `-` sorts descending; several
    /// columns can be given separated by commas (`name,-id`). Unknown columns
    /// are ignored.
    ///
    /// Use this instead of `order_by(user_input)`: sorting by any column
    /// lets a visitor work out values they cannot see (such as password
    /// hashes) from the order of the results.
    ///
    /// ```
    /// # fn q(db: chyabrung_db::Db, sort: &str) {
    /// db.table("posts").sort(sort, &["title", "created_at"]);
    /// # }
    /// ```
    pub fn sort(mut self, input: &str, allowed: &[&str]) -> Self {
        for part in input.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            let (column, desc) = match part.strip_prefix('-') {
                Some(c) => (c.trim(), true),
                None => (part.strip_prefix('+').unwrap_or(part).trim(), false),
            };
            if allowed.contains(&column) {
                self.orders.push(Order::Column(column.into(), desc));
            }
        }
        self
    }

    /// Raw `ORDER BY` expression (e.g. `"RANDOM()"`, `"score DESC NULLS LAST"`).
    pub fn order_by_raw(mut self, expr: &str) -> Self {
        self.orders.push(Order::Raw(expr.into()));
        self
    }

    /// Newest first by `created_at`.
    pub fn latest(self) -> Self {
        self.order_by_desc("created_at")
    }

    /// Oldest first by `created_at`.
    pub fn oldest(self) -> Self {
        self.order_by("created_at")
    }

    /// Raw `ORDER BY` expression with `?` bindings.
    pub fn order_by_raw_bind(mut self, expr: &str, binds: impl IntoIterator<Item = Value>) -> Self {
        self.orders.push(Order::RawBind(expr.into(), binds.into_iter().collect()));
        self
    }

    /// Full-text search over `columns` using the database's own engine,
    /// ordered by relevance. See [`crate::search`] for the index each
    /// database needs. An empty `term` leaves the query unchanged.
    ///
    /// ```
    /// # async fn run(db: chyabrung_db::Db) -> chyabrung_core::Result<()> {
    /// let rows: Vec<serde_json::Value> = db.table("posts").search(&["title", "body"], "drum").limit(10).get().await?;
    /// # Ok(()) }
    /// ```
    pub fn search(self, columns: &[&str], term: &str) -> Self {
        crate::search::apply(self, "id", columns, term)
    }

    /// Like [`search`](Self::search) for a table whose integer key is not `id`
    /// (SQLite maps FTS rows to that column).
    pub fn search_by_key(self, key: &str, columns: &[&str], term: &str) -> Self {
        crate::search::apply(self, key, columns, term)
    }

    /// Remove all orderings.
    pub fn reorder(mut self) -> Self {
        self.orders.clear();
        self
    }

    /// `LIMIT n`.
    pub fn limit(mut self, n: u64) -> Self {
        self.limit = Some(n.min(MOST_ROWS));
        self
    }

    /// Alias of [`limit`](Self::limit).
    pub fn take(self, n: u64) -> Self {
        self.limit(n)
    }

    /// `OFFSET n`.
    pub fn offset(mut self, n: u64) -> Self {
        self.offset = Some(n.min(MOST_ROWS));
        self
    }

    /// Alias of [`offset`](Self::offset).
    pub fn skip(self, n: u64) -> Self {
        self.offset(n)
    }

    /// `UNION` with another query (duplicates removed).
    pub fn union(mut self, other: QueryBuilder) -> Self {
        self.absorb_error(&other);
        self.unions.push((Box::new(other), false));
        self
    }

    /// `UNION ALL` with another query.
    pub fn union_all(mut self, other: QueryBuilder) -> Self {
        self.absorb_error(&other);
        self.unions.push((Box::new(other), true));
        self
    }

    /// `SELECT ... FOR UPDATE` (use inside a transaction; ignored on SQLite).
    pub fn lock_for_update(mut self) -> Self {
        self.lock = Some(Lock::Update);
        self
    }

    /// `SELECT ... FOR UPDATE SKIP LOCKED`: leave out rows another transaction
    /// has locked, so workers don't wait for each other. PostgreSQL, MySQL 8
    /// and MariaDB 10.6 or newer; ignored on SQLite.
    pub fn lock_for_update_skip_locked(mut self) -> Self {
        self.lock = Some(Lock::UpdateSkipLocked);
        self
    }

    /// Shared lock: `FOR SHARE` / `LOCK IN SHARE MODE` (ignored on SQLite).
    pub fn shared_lock(mut self) -> Self {
        self.lock = Some(Lock::Share);
        self
    }

    /// Whether this query has any `WHERE` clause.
    pub fn has_wheres(&self) -> bool {
        !self.wheres.is_empty() || !self.always.is_empty()
    }

    fn check(&self) -> Result<()> {
        match &self.error {
            Some(e) => Err(Error::internal(format!("Invalid query on `{}`: {e}", self.table))),
            None => Ok(()),
        }
    }

    // ---- rendering ----------------------------------------------------------------

    fn collect_tables(&self, out: &mut Vec<String>) {
        let push = |t: &str, out: &mut Vec<String>| {
            if !out.iter().any(|seen| seen == t) {
                out.push(t.to_string());
            }
        };
        push(&self.table, out);
        for (_, t, ..) in &self.joins {
            push(t, out);
        }
        fn walk(cs: &[Clause], out: &mut Vec<String>) {
            for c in cs {
                match c {
                    Clause::Group { clauses, .. } => walk(clauses, out),
                    Clause::Exists { sub, .. } | Clause::InSub { sub, .. } => sub.collect_tables(out),
                    _ => {}
                }
            }
        }
        walk(&self.wheres, out);
        walk(&self.always, out);
        for (s, ..) in &self.sub_selects {
            s.collect_tables(out);
        }
        for (u, _) in &self.unions {
            u.collect_tables(out);
        }
    }

    /// Column types for every table this query touches (Postgres only).
    async fn types(&self) -> Result<Option<Arc<ColumnTypes>>> {
        if self.d() != Dialect::Postgres {
            return Ok(None);
        }
        let mut tables = Vec::new();
        self.collect_tables(&mut tables);
        self.db.column_types(&tables).await
    }

    async fn new_sql(&self) -> Result<Sql> {
        Ok(Sql::new(self.d(), self.types().await?))
    }

    fn render_clauses(&self, clauses: &[Clause], sql: &mut Sql) {
        let d = self.d();
        let table = self.table_name().to_string();
        for (i, w) in clauses.iter().enumerate() {
            if i > 0 {
                sql.push(if w.is_or() { " OR " } else { " AND " });
            }
            match w {
                Clause::Basic { column, op, value, .. } => {
                    sql.push(&d.quote_ident(column));
                    sql.push(&format!(" {op} "));
                    sql.bind_for(&table, column, value.clone());
                }
                Clause::In { column, values, not, .. } => {
                    if values.is_empty() {
                        sql.push(if *not { "1 = 1" } else { "1 = 0" });
                        continue;
                    }
                    sql.push(&d.quote_ident(column));
                    sql.push(if *not { " NOT IN (" } else { " IN (" });
                    sql.bind_list(&table, column, values);
                    sql.push(")");
                }
                Clause::Null { column, not, .. } => {
                    sql.push(&d.quote_ident(column));
                    sql.push(if *not { " IS NOT NULL" } else { " IS NULL" });
                }
                Clause::Raw { sql: raw, binds, .. } => {
                    sql.push("(");
                    sql.push_raw_with_binds(raw, binds);
                    sql.push(")");
                }
                Clause::Column { a, op, b, .. } => {
                    sql.push(&format!("{} {op} {}", d.quote_ident(a), d.quote_ident(b)));
                }
                Clause::Between { column, low, high, not, .. } => {
                    sql.push(&d.quote_ident(column));
                    sql.push(if *not { " NOT BETWEEN " } else { " BETWEEN " });
                    sql.bind_for(&table, column, low.clone());
                    sql.push(" AND ");
                    sql.bind_for(&table, column, high.clone());
                }
                Clause::Group { clauses, .. } => {
                    sql.push("(");
                    self.render_clauses(clauses, sql);
                    sql.push(")");
                }
                Clause::Exists { not, sub, .. } => {
                    sql.push(if *not { "NOT EXISTS (" } else { "EXISTS (" });
                    sub.render_select(sql, true);
                    sql.push(")");
                }
                Clause::InSub { column, not, sub, .. } => {
                    sql.push(&d.quote_ident(column));
                    sql.push(if *not { " NOT IN (" } else { " IN (" });
                    sub.render_select(sql, true);
                    sql.push(")");
                }
            }
        }
    }

    fn render_wheres(&self, sql: &mut Sql) {
        let conditions = self.conditions();
        if conditions.is_empty() {
            return;
        }
        sql.push(" WHERE ");
        self.render_clauses(&conditions, sql);
    }

    /// The end of an `UPDATE` or `DELETE`: only the rows this query selects,
    /// with its joins, order, limit and offset.
    fn render_write_target(&self, sql: &mut Sql) -> Result<()> {
        if !self.groups.is_empty() || !self.havings.is_empty() || !self.unions.is_empty() {
            return Err(Error::internal(format!("An update or delete on `{}` can't use GROUP BY, HAVING or UNION", self.table)));
        }
        if self.limit.is_none() && self.offset.is_none() && self.joins.is_empty() {
            self.render_wheres(sql);
            return Ok(());
        }
        let d = self.d();
        let name = d.quote_ident(self.reference());
        // The database's own row address: works whatever the key is called.
        let (row, select) = match d {
            Dialect::Sqlite => ("rowid", format!("{name}.rowid")),
            Dialect::Postgres => ("(tableoid, ctid)", format!("{name}.tableoid, {name}.ctid")),
            Dialect::MySql if self.offset.is_some() || !self.joins.is_empty() => {
                return Err(Error::internal(format!(
                    "MySQL can't update or delete rows of `{}` with an offset or a join: fetch the keys first, then use `where_in`",
                    self.table
                )))
            }
            Dialect::MySql => {
                self.render_wheres(sql);
                self.render_tail(sql);
                return Ok(());
            }
        };
        sql.push(&format!(" WHERE {row} IN (SELECT {select}"));
        self.render_from(sql);
        self.render_tail(sql);
        sql.push(")");
        Ok(())
    }

    fn render_from(&self, sql: &mut Sql) {
        let d = self.d();
        sql.push(" FROM ");
        sql.push(&d.quote_ident(&self.table));
        for (kind, table, a, op, b) in &self.joins {
            sql.push(&format!(" {kind} JOIN {} ON {} {op} {}", d.quote_ident(table), d.quote_ident(a), d.quote_ident(b)));
        }
        self.render_wheres(sql);
        if !self.groups.is_empty() {
            let g: Vec<String> = self.groups.iter().map(|c| d.quote_ident(c)).collect();
            sql.push(&format!(" GROUP BY {}", g.join(", ")));
        }
        if !self.havings.is_empty() {
            sql.push(" HAVING ");
            self.render_clauses(&self.havings, sql);
        }
    }

    fn render_columns(&self, sql: &mut Sql) {
        let d = self.d();
        // Raw selects replace `*`; sub-selects add to `table.*` (so counts sit next to the row).
        let mut parts: Vec<String> = self.columns.iter().map(|c| d.quote_ident(c)).collect();
        if parts.is_empty() && self.raw_selects.is_empty() {
            let all = self.sub_selects.is_empty() && (self.joins.is_empty() || !self.own_columns);
            parts.push(if all { "*".into() } else { format!("{}.*", d.quote_ident(self.reference())) });
        }
        let mut first = parts.is_empty();
        sql.push(&parts.join(", "));
        for (expr, binds) in &self.raw_selects {
            if !first {
                sql.push(", ");
            }
            first = false;
            sql.push_raw_with_binds(expr, binds);
        }
        for (sub, alias, exists) in &self.sub_selects {
            sql.push(if first { "" } else { ", " });
            sql.push(if *exists { "EXISTS (" } else { "(" });
            first = false;
            sub.render_select(sql, true);
            sql.push(&format!(") AS {}", d.quote_ident(alias)));
        }
    }

    fn render_select(&self, sql: &mut Sql, with_tail: bool) {
        sql.push("SELECT ");
        if self.distinct {
            sql.push("DISTINCT ");
        }
        self.render_columns(sql);
        self.render_from(sql);
        if !with_tail {
            return;
        }
        for (i, (u, all)) in self.unions.iter().enumerate() {
            sql.push(if *all { " UNION ALL " } else { " UNION " });
            // Its own limit or union must not become part of the whole query.
            let whole = u.limit.is_some() || u.offset.is_some() || !u.unions.is_empty();
            if whole {
                sql.push("SELECT * FROM (");
            }
            u.render_select(sql, whole);
            if whole {
                sql.push(&format!(") AS chy_union_{i}"));
            }
        }
        self.render_tail(sql);
    }

    fn render_orders(&self, sql: &mut Sql) {
        let d = self.d();
        for (i, o) in self.orders.iter().enumerate() {
            sql.push(if i == 0 { " ORDER BY " } else { ", " });
            match o {
                Order::Column(c, desc) => {
                    sql.push(&format!("{} {}", d.quote_ident(c), if *desc { "DESC" } else { "ASC" }))
                }
                Order::Raw(r) => sql.push(r),
                Order::RawBind(r, binds) => sql.push_raw_with_binds(r, binds),
            }
        }
    }

    fn render_tail(&self, sql: &mut Sql) {
        let d = self.d();
        self.render_orders(sql);
        match (self.limit, self.offset) {
            (Some(l), Some(o)) => sql.push(&format!(" LIMIT {l} OFFSET {o}")),
            (Some(l), None) => sql.push(&format!(" LIMIT {l}")),
            (None, Some(o)) => match d {
                Dialect::MySql => sql.push(&format!(" LIMIT 18446744073709551615 OFFSET {o}")),
                Dialect::Postgres => sql.push(&format!(" OFFSET {o}")),
                Dialect::Sqlite => sql.push(&format!(" LIMIT -1 OFFSET {o}")),
            },
            (None, None) => {}
        }
        match (self.lock, d) {
            (Some(Lock::Update), Dialect::Postgres | Dialect::MySql) => sql.push(" FOR UPDATE"),
            (Some(Lock::UpdateSkipLocked), Dialect::Postgres | Dialect::MySql) => sql.push(" FOR UPDATE SKIP LOCKED"),
            (Some(Lock::Share), Dialect::Postgres) => sql.push(" FOR SHARE"),
            (Some(Lock::Share), Dialect::MySql) => sql.push(" LOCK IN SHARE MODE"),
            _ => {}
        }
    }

    /// Render the `SELECT` statement (for debugging and tests). Postgres type
    /// casts are added only when the query runs.
    pub fn to_select_sql(&self) -> Sql {
        let mut sql = Sql::new(self.d(), None);
        self.render_select(&mut sql, true);
        sql
    }

    // ---- reading --------------------------------------------------------------------

    pub(crate) async fn get_rows(&self) -> Result<Vec<crate::de::Row>> {
        self.check()?;
        if self.lock.is_some() && self.d() == Dialect::Postgres && (self.distinct || !self.groups.is_empty() || !self.unions.is_empty()) {
            return Err(Error::internal(format!(
                "PostgreSQL can't lock the rows of a query with `distinct`, `group_by` or `union` (on `{}`): get their ids first, then lock those rows",
                self.table
            )));
        }
        let mut sql = self.new_sql().await?;
        self.render_select(&mut sql, true);
        self.db.exec.fetch(&sql.text, &sql.binds, self.db.log).await
    }

    /// Whether the rows can be counted for each value of a column.
    pub(crate) fn counts_per(&self) -> bool {
        !self.distinct && self.unions.is_empty() && self.groups.is_empty()
    }

    /// The rows, with the limit and offset counted for each value of `column`.
    pub(crate) async fn get_rows_per(&self, column: &str) -> Result<Vec<crate::de::Row>> {
        self.check()?;
        if !self.counts_per() {
            return Err(Error::internal(format!("A limit for each parent can't be used with distinct, union or group_by on `{}`", self.table)));
        }
        let mut sql = self.new_sql().await?;
        self.render_rows_per(&mut sql, column);
        self.db.exec.fetch(&sql.text, &sql.binds, self.db.log).await
    }

    fn render_rows_per(&self, sql: &mut Sql, column: &str) {
        sql.push("SELECT * FROM (SELECT ");
        self.render_columns(sql);
        sql.push(&format!(", ROW_NUMBER() OVER (PARTITION BY {}", self.d().quote_ident(column)));
        self.render_orders(sql);
        sql.push(") AS chy_row");
        self.render_from(sql);
        let (limit, offset) = self.window();
        sql.push(&format!(") AS chy_rows WHERE chy_row > {offset}"));
        if let Some(limit) = limit {
            sql.push(&format!(" AND chy_row <= {}", offset.saturating_add(limit)));
        }
        sql.push(" ORDER BY chy_row");
    }

    /// Write this query's table in front of its plain column names, so they
    /// stay clear next to a joined table.
    pub(crate) fn qualified(self) -> Self {
        self.qualify(|_| true)
    }

    /// [`qualified`](Self::qualified) for these columns only: other names may
    /// belong to a joined table.
    pub(crate) fn qualified_columns(self, columns: &[&str]) -> Self {
        self.qualify(|name| columns.contains(&name))
    }

    fn qualify(mut self, ours: impl Fn(&str) -> bool) -> Self {
        let table = self.reference().to_string();
        let aliases: Vec<String> = self.sub_selects.iter().map(|(_, alias, _)| alias.clone()).collect();
        let full = |c: &mut String| {
            if !c.contains(['.', '(']) && !aliases.contains(c) && ours(c.split_whitespace().next().unwrap_or(c)) {
                *c = format!("{table}.{c}");
            }
        };
        fn walk(clauses: &mut [Clause], full: &impl Fn(&mut String)) {
            for clause in clauses {
                match clause {
                    Clause::Basic { column, .. }
                    | Clause::In { column, .. }
                    | Clause::Null { column, .. }
                    | Clause::Between { column, .. }
                    | Clause::InSub { column, .. } => full(column),
                    Clause::Column { a, b, .. } => {
                        full(a);
                        full(b);
                    }
                    Clause::Group { clauses, .. } => walk(clauses, full),
                    Clause::Raw { .. } | Clause::Exists { .. } => {}
                }
            }
        }
        self.columns.iter_mut().chain(&mut self.groups).for_each(full);
        walk(&mut self.wheres, &full);
        walk(&mut self.always, &full);
        for order in &mut self.orders {
            if let Order::Column(c, _) = order {
                full(c);
            }
        }
        self
    }

    /// `table.*`, when the query names no columns itself.
    pub(crate) fn or_select_all(self) -> Self {
        if self.columns.is_empty() && self.raw_selects.is_empty() {
            let all = format!("{}.*", self.reference());
            return self.select(&[&all]);
        }
        self
    }

    /// Also select these columns, when the query names its columns itself.
    pub(crate) fn also_select<'a>(mut self, columns: impl IntoIterator<Item = &'a str>) -> Self {
        if self.columns.is_empty() && self.raw_selects.is_empty() {
            return self;
        }
        let bare = |c: &str| c.rsplit(['.', ' ']).next().unwrap_or(c).to_string();
        for column in columns {
            if !self.columns.iter().any(|c| bare(c) == "*" || bare(c) == bare(column)) {
                self.columns.push(column.to_string());
            }
        }
        self
    }

    /// Fetch all matching rows as `T`.
    pub async fn get<T: DeserializeOwned>(&self) -> Result<Vec<T>> {
        let rows = self.get_rows().await?;
        rows.into_iter().map(|r| from_row(r).map_err(row_err::<T>)).collect()
    }

    /// Fetch rows as JSON objects.
    pub async fn get_json(&self) -> Result<Vec<serde_json::Value>> {
        let rows = self.get_rows().await?;
        Ok(rows.iter().map(|r| serde_json::Value::Object(row_to_json(r))).collect())
    }

    /// Fetch the first matching row.
    pub async fn first<T: DeserializeOwned>(&self) -> Result<Option<T>> {
        Ok(self.clone().limit(1).get().await?.into_iter().next())
    }

    /// Fetch the first matching row or fail with `404`.
    pub async fn first_or_fail<T: DeserializeOwned>(&self) -> Result<T> {
        self.first()
            .await?
            .ok_or_else(|| Error::not_found(format!("No matching record in `{}`", self.table)))
    }

    /// Find a row by its `id` column, failing with `404` if it does not exist.
    pub async fn find<T: DeserializeOwned>(&self, id: impl Into<Value>) -> Result<T> {
        self.find_by("id", id).await
    }

    /// Find a row by a key column, failing with `404`.
    pub async fn find_by<T: DeserializeOwned>(&self, column: &str, id: impl Into<Value>) -> Result<T> {
        let id = id.into();
        let missing = Error::not_found(format!("Record {id} not found in `{}`", self.table));
        let is_text = matches!(id, Value::Text(_));
        match self.clone().where_always(|q| q.where_(column, id)).first().await {
            Err(e) if is_text && no_such_key(&e) => Err(missing),
            found => found?.ok_or(missing),
        }
    }

    /// Count matching rows (correct with `GROUP BY`, `DISTINCT` and unions).
    pub async fn count(&self) -> Result<i64> {
        self.aggregate("COUNT(*)").await.map(|v| v.unwrap_or(0))
    }

    /// Whether any row matches.
    pub async fn exists(&self) -> Result<bool> {
        Ok(self.clone().limit(1).get::<serde_json::Value>().await?.into_iter().next().is_some())
    }

    /// Whether no row matches.
    pub async fn doesnt_exist(&self) -> Result<bool> {
        Ok(!self.exists().await?)
    }

    /// `SUM(column)`, 0 without rows. Read whole numbers as `i64`, and money
    /// in a `DECIMAL` column as `String`: an `f64` rounds large totals.
    ///
    /// ```no_run
    /// # use chyabrung_db::Db;
    /// # async fn run(db: Db) -> chyabrung_core::Result<()> {
    /// let cents: i64 = db.table("orders").sum("cents").await?;
    /// let total: String = db.table("orders").sum("total").await?;
    /// # Ok(()) }
    /// ```
    pub async fn sum<T: DeserializeOwned>(&self, column: &str) -> Result<T> {
        let c = self.d().quote_ident(column);
        let sum = self.aggregate(&format!("COALESCE(SUM({c}), 0)")).await?;
        sum.ok_or_else(|| Error::internal(format!("The sum of `{column}` in `{}` could not be read", self.table)))
    }

    /// `AVG(column)`.
    pub async fn avg(&self, column: &str) -> Result<Option<f64>> {
        let c = self.d().quote_ident(column);
        self.aggregate::<f64>(&format!("AVG({c})")).await
    }

    /// `MAX(column)`.
    pub async fn max<T: DeserializeOwned>(&self, column: &str) -> Result<Option<T>> {
        let c = self.d().quote_ident(column);
        self.aggregate(&format!("MAX({c})")).await
    }

    /// `MIN(column)`.
    pub async fn min<T: DeserializeOwned>(&self, column: &str) -> Result<Option<T>> {
        let c = self.d().quote_ident(column);
        self.aggregate(&format!("MIN({c})")).await
    }

    async fn aggregate<T: DeserializeOwned>(&self, expr: &str) -> Result<Option<T>> {
        self.check()?;
        let mut sql = self.new_sql().await?;
        let complex = !self.groups.is_empty() || !self.unions.is_empty() || self.distinct;
        if complex {
            // Aggregate over the full query as a derived table.
            sql.push(&format!("SELECT {expr} AS aggregate FROM ("));
            let mut inner = self.clone();
            inner.orders.clear();
            inner.limit = None;
            inner.offset = None;
            // PostgreSQL locks no rows of a grouped query, and counting needs no lock.
            inner.lock = None;
            inner.name_columns_apart();
            inner.render_select(&mut sql, true);
            sql.push(") AS chy_aggregate");
        } else {
            sql.push(&format!("SELECT {expr} AS aggregate"));
            self.render_from(&mut sql);
        }
        let rows = self.db.exec.fetch(&sql.text, &sql.binds, self.db.log).await.map_err(|e| {
            // 1060 of MySQL, for a `*` over joined tables.
            if complex && e.message().contains("Duplicate column name") {
                let why = "two columns have the same name: list the columns with `.select(..)`, and name one of them like `teams.id as team_id`";
                return Error::internal(format!("The rows of this query on `{}` can't be counted, because {why}", self.table));
            }
            e
        })?;
        match rows.into_iter().next() {
            Some(row) => from_row::<Option<T>>(row).map_err(row_err::<T>),
            None => Ok(None),
        }
    }

    /// Fetch a single column's values.
    pub async fn pluck<T: DeserializeOwned>(&self, column: &str) -> Result<Vec<T>> {
        self.clone().select(&[column]).get().await
    }

    /// MySQL can't count rows with two columns of the same name (`users.id`, `teams.id`).
    fn name_columns_apart(&mut self) {
        let mut seen: Vec<String> = Vec::new();
        for (i, column) in self.columns.iter_mut().enumerate() {
            let name = column.rsplit(['.', ' ']).next().unwrap_or_default().to_lowercase();
            if name != "*" && !column.contains(' ') && seen.contains(&name) {
                *column = format!("{column} as chy_{i}");
            }
            seen.push(name);
        }
    }

    /// The same order with a model's key at the end, so that rows that are
    /// equal by the others stay in one place from page to page.
    pub(crate) fn then_by_key(mut self, table: &str, key: &str) -> Self {
        // These can only be ordered by what they select.
        let whole = self.columns.is_empty() && self.raw_selects.is_empty();
        if !self.groups.is_empty() || !self.unions.is_empty() || (self.distinct && !whole) {
            return self;
        }
        let full = format!("{table}.{key}");
        if self.orders.iter().any(|o| matches!(o, Order::Column(c, _) if *c == key || *c == full)) {
            return self;
        }
        let down = matches!(self.orders.last(), Some(Order::Column(_, true)));
        self.orders.push(Order::Column(full, down));
        self
    }

    /// Read `*` with a join as the columns of this table only.
    pub(crate) fn own_columns(mut self) -> Self {
        self.own_columns = true;
        self
    }

    pub(crate) fn has_joins(&self) -> bool {
        !self.joins.is_empty()
    }

    /// The query of one page, and the page without its rows. No query for a
    /// page after the last one: a visitor can ask for any number.
    pub(crate) async fn page<T>(self, page: u64, per_page: u64) -> Result<(Option<Self>, Page<T>)> {
        if self.window() != (None, 0) {
            return Err(Error::internal(format!(
                "`paginate` on `{}` chooses the limit and offset itself: remove `.limit(..)` and `.offset(..)`, or use `.get()`",
                self.table
            )));
        }
        let per_page = per_page.clamp(1, 1000);
        let current_page = page.max(1);
        let total = self.clone().reorder().count().await?;
        let last_page = (total.max(0) as u64).div_ceil(per_page).max(1);
        let rows = (current_page <= last_page).then(|| self.limit(per_page).offset(page_offset(current_page, per_page)));
        Ok((rows, Page { data: Vec::new(), total, per_page, current_page, last_page }))
    }

    /// Paginate results (`page` is 1-based). Give the query an order that no
    /// two rows share, such as the `id` at the end: otherwise a row can be on
    /// two pages, or on none.
    pub async fn paginate<T: DeserializeOwned>(&self, page: u64, per_page: u64) -> Result<Page<T>> {
        let (rows, mut page) = self.clone().page(page, per_page).await?;
        if let Some(rows) = rows {
            page.data = rows.get().await?;
        }
        Ok(page)
    }

    /// The query's own limit and offset.
    pub(crate) fn window(&self) -> (Option<u64>, u64) {
        (self.limit, self.offset.unwrap_or(0))
    }

    pub(crate) fn with_window(mut self, limit: u64, offset: u64) -> Self {
        self.limit = Some(limit);
        self.offset = (offset > 0).then_some(offset);
        self
    }

    /// Process results in chunks of `size` rows (by `LIMIT`/`OFFSET`; give the
    /// query a stable `order_by`). A `limit` and `offset` of the query choose
    /// the rows, as in a select. Stops at the first error.
    ///
    /// ```no_run
    /// # use chyabrung_db::Db;
    /// # async fn run(db: Db) -> chyabrung_core::Result<()> {
    /// db.table("users").order_by("id").chunk(500, |users: Vec<serde_json::Value>| async move {
    ///     println!("{} users", users.len());
    ///     Ok(())
    /// }).await?;
    /// # Ok(()) }
    /// ```
    pub async fn chunk<T, F, Fut>(&self, size: u64, mut f: F) -> Result<u64>
    where
        T: DeserializeOwned,
        F: FnMut(Vec<T>) -> Fut,
        Fut: Future<Output = Result<()>>,
    {
        let size = size.max(1);
        let (most, mut offset) = self.window();
        let mut total = 0;
        loop {
            let size = most.map_or(size, |most| size.min(most - total));
            if size == 0 {
                break;
            }
            let rows: Vec<T> = self.clone().with_window(size, offset).get().await?;
            let n = rows.len() as u64;
            if n == 0 {
                break;
            }
            total += n;
            f(rows).await?;
            if n < size {
                break;
            }
            offset += size;
        }
        Ok(total)
    }

    // ---- writing ----------------------------------------------------------------------

    /// Say which columns hold bytes, and which hold any JSON.
    pub(crate) fn holding(mut self, bytes: &'static [&'static str], json: &'static [&'static str]) -> Self {
        (self.bytes, self.json) = (bytes, json);
        self
    }

    fn is_fixed(&self, column: &str) -> bool {
        self.fixed.iter().any(|(fixed, _)| same_column(fixed, column))
    }

    fn object(&self, data: &impl Serialize) -> Result<Vec<(String, Value)>> {
        match serde_json::to_value(data)? {
            serde_json::Value::Object(map) => Ok(values_of(map, self.bytes, self.json)),
            other => Err(Error::internal(format!("Expected a struct or JSON object to insert/update, got {other}"))),
        }
    }

    /// A row to insert, with the columns [`scoped_to`](Self::scoped_to) sets.
    fn new_row(&self, data: &impl Serialize) -> Result<Vec<(String, Value)>> {
        let mut row = self.object(data)?;
        row.retain(|(k, _)| !self.is_fixed(k));
        row.extend(self.fixed.iter().cloned());
        Ok(row)
    }

    /// The columns of all rows, and their values: `None` where a row leaves one out.
    fn objects<T: Serialize>(&self, rows: &[T]) -> Result<(Vec<String>, Vec<Cells>)> {
        let mut columns: Vec<String> = Vec::new();
        let mut maps = Vec::with_capacity(rows.len());
        for r in rows {
            let obj = self.new_row(r)?;
            for (k, _) in &obj {
                if !columns.contains(k) {
                    columns.push(k.clone());
                }
            }
            maps.push(obj);
        }
        let values = maps
            .into_iter()
            .map(|obj| {
                columns
                    .iter()
                    .map(|c| obj.iter().find(|(k, _)| k == c).map(|(_, v)| v.clone()))
                    .collect()
            })
            .collect();
        Ok((columns, values))
    }

    fn insert_values_sql(&self, sql: &mut Sql, verb: &str, columns: &[String], rows: &[Cells]) {
        let d = self.d();
        let table = self.table_name().to_string();
        if columns.is_empty() {
            let values = if d == Dialect::MySql { "() VALUES ()" } else { "DEFAULT VALUES" };
            return sql.push(&format!("{verb} {} {values}", d.quote_ident(&self.table)));
        }
        sql.push(&format!("{verb} {} (", d.quote_ident(&self.table)));
        let names: Vec<String> = columns.iter().map(|k| d.quote_ident(k)).collect();
        sql.push(&names.join(", "));
        sql.push(") VALUES ");
        for (r, row) in rows.iter().enumerate() {
            if r > 0 {
                sql.push(", ");
            }
            sql.push("(");
            for (i, v) in row.iter().enumerate() {
                if i > 0 {
                    sql.push(", ");
                }
                match v {
                    Some(v) => sql.bind_for(&table, &columns[i], v.clone()),
                    None => sql.push("DEFAULT"),
                }
            }
            sql.push(")");
        }
    }

    /// Insert a row from any `Serialize` struct or JSON object. Returns affected rows.
    pub async fn insert(&self, data: &impl Serialize) -> Result<u64> {
        self.insert_many(std::slice::from_ref(data)).await
    }

    /// Insert several rows at once: all of them, or none. A column that a row
    /// leaves out gets its default. Returns affected rows.
    pub async fn insert_many<T: Serialize>(&self, rows: &[T]) -> Result<u64> {
        self.check()?;
        if rows.is_empty() {
            return Ok(0);
        }
        let (columns, values) = self.objects(rows)?;
        self.insert_values("INSERT INTO", &columns, &values, "").await
    }

    /// Insert in as many statements as the database needs for so many values.
    /// All rows are inserted, or none.
    async fn insert_values(&self, verb: &str, columns: &[String], rows: &[Cells], end: &str) -> Result<u64> {
        let most = self.d().max_binds();
        let mut statements = Vec::new();
        // SQLite has no `DEFAULT` among the values: rows go together when they have the same columns.
        let split = self.d() == Dialect::Sqlite;
        for rows in rows.chunk_by(|a, b| !split || a.iter().map(Option::is_some).eq(b.iter().map(Option::is_some))) {
            let (mut columns, mut rows) = (columns.to_vec(), rows.to_vec());
            if split {
                let first = rows[0].clone();
                columns = columns.into_iter().zip(&first).filter(|(_, v)| v.is_some()).map(|(c, _)| c).collect();
                rows.iter_mut().for_each(|row| row.retain(Option::is_some));
            }
            let size = if columns.is_empty() { 1 } else { (most / columns.len()).max(1) };
            for rows in rows.chunks(size) {
                let mut sql = self.new_sql().await?;
                self.insert_values_sql(&mut sql, verb, &columns, rows);
                if !columns.is_empty() {
                    sql.push(end);
                }
                statements.push(sql);
            }
        }
        if let [sql] = &statements[..] {
            return Ok(self.db.exec.execute(&sql.text, &sql.binds, self.db.log).await?.rows_affected);
        }
        self.db
            .transaction(|db| async move {
                let mut affected = 0;
                for sql in &statements {
                    affected += db.exec.execute(&sql.text, &sql.binds, db.log).await?.rows_affected;
                }
                Ok(affected)
            })
            .await
    }

    /// Insert rows, silently skipping ones that violate a unique constraint.
    pub async fn insert_or_ignore<T: Serialize>(&self, rows: &[T]) -> Result<u64> {
        self.check()?;
        if rows.is_empty() {
            return Ok(0);
        }
        let (columns, values) = self.objects(rows)?;
        match self.d() {
            Dialect::MySql => self.insert_values("INSERT IGNORE INTO", &columns, &values, "").await,
            _ => self.insert_values("INSERT INTO", &columns, &values, " ON CONFLICT DO NOTHING").await,
        }
    }

    /// Insert rows or update them when `unique_by` already exists.
    ///
    /// `update` lists the columns to overwrite (empty = every inserted column
    /// except `unique_by`). `unique_by` must match a unique index (Postgres
    /// and SQLite use it as the conflict target; MySQL uses any unique key).
    ///
    /// ```no_run
    /// # use chyabrung_db::Db;
    /// # async fn run(db: Db) -> chyabrung_core::Result<()> {
    /// db.table("prices")
    ///     .upsert(&[serde_json::json!({"sku": "CHY-1", "price": 99})], &["sku"], &["price"])
    ///     .await?;
    /// # Ok(()) }
    /// ```
    pub async fn upsert<T: Serialize>(&self, rows: &[T], unique_by: &[&str], update: &[&str]) -> Result<u64> {
        self.check()?;
        if rows.is_empty() {
            return Ok(0);
        }
        if unique_by.is_empty() {
            return Err(Error::internal("upsert needs at least one `unique_by` column"));
        }
        if let Some((c, _)) = self.fixed.iter().find(|(c, _)| !unique_by.contains(&c.as_str())) {
            return Err(Error::internal(format!(
                "upsert on `{}` needs `{c}` in `unique_by` (and in the unique index), or it could change rows outside this scope",
                self.table
            )));
        }
        let (columns, values) = self.objects(rows)?;
        let d = self.d();
        let update: Vec<String> = if update.is_empty() {
            columns.iter().filter(|c| !unique_by.contains(&c.as_str())).cloned().collect()
        } else {
            update.iter().map(|s| s.to_string()).collect()
        };
        let end = match d {
            Dialect::MySql => {
                let sets: Vec<String> = if update.is_empty() {
                    let c = d.quote_ident(unique_by[0]);
                    vec![format!("{c} = {c}")]
                } else {
                    update.iter().map(|c| format!("{0} = VALUES({0})", d.quote_ident(c))).collect()
                };
                format!(" ON DUPLICATE KEY UPDATE {}", sets.join(", "))
            }
            _ => {
                let target: Vec<String> = unique_by.iter().map(|c| d.quote_ident(c)).collect();
                if update.is_empty() {
                    format!(" ON CONFLICT ({}) DO NOTHING", target.join(", "))
                } else {
                    let sets: Vec<String> =
                        update.iter().map(|c| format!("{0} = excluded.{0}", d.quote_ident(c))).collect();
                    format!(" ON CONFLICT ({}) DO UPDATE SET {}", target.join(", "), sets.join(", "))
                }
            }
        };
        self.insert_values("INSERT INTO", &columns, &values, &end).await
    }

    /// Insert a row and return the new `id`. Fields that are `null` are skipped
    /// so auto-increment ids are generated.
    pub async fn insert_get_id(&self, data: &impl Serialize) -> Result<i64> {
        let id = self.insert_get_key(data, "id").await?;
        from_row::<i64>(vec![("id".into(), id)]).map_err(row_err::<i64>)
    }

    /// Insert a row and return the key the database gave it.
    pub(crate) async fn insert_get_key(&self, data: &impl Serialize, pk: &str) -> Result<Value> {
        self.check()?;
        let cols = self.new_row(data)?.into_iter().filter(|(_, v)| !v.is_null());
        let (columns, values): (Vec<String>, Cells) = cols.map(|(c, v)| (c, Some(v))).unzip();
        let mut sql = self.new_sql().await?;
        self.insert_values_sql(&mut sql, "INSERT INTO", &columns, &[values]);
        if matches!(self.d(), Dialect::Postgres | Dialect::Sqlite) {
            sql.push(&format!(" RETURNING {}", self.d().quote_ident(pk)));
            let rows = self.db.exec.fetch(&sql.text, &sql.binds, self.db.log).await?;
            let key = rows.into_iter().next().and_then(|row| row.into_iter().next());
            return key.map(|(_, key)| key).ok_or_else(|| Error::internal("INSERT ... RETURNING returned no row"));
        }
        let res = self.db.exec.execute(&sql.text, &sql.binds, self.db.log).await?;
        res.last_insert_id
            .map(Value::Int)
            .ok_or_else(|| Error::internal("The database did not report the inserted id"))
    }

    /// Update matching rows with the given fields. Returns affected rows.
    /// Joins, `order_by`, `limit` and `offset` choose the rows, as in a select
    /// (MySQL: `order_by` and `limit` only).
    pub async fn update(&self, data: &impl Serialize) -> Result<u64> {
        self.check()?;
        let mut cols = self.object(data)?;
        cols.retain(|(k, _)| !self.is_fixed(k));
        if cols.is_empty() {
            return Ok(0);
        }
        let d = self.d();
        let table = self.table_name().to_string();
        let mut sql = self.new_sql().await?;
        sql.push(&format!("UPDATE {} SET ", d.quote_ident(&self.table)));
        for (i, (k, v)) in cols.into_iter().enumerate() {
            if i > 0 {
                sql.push(", ");
            }
            sql.push(&format!("{} = ", d.quote_ident(&k)));
            sql.bind_for(&table, &k, v);
        }
        self.render_write_target(&mut sql)?;
        Ok(self.db.exec.execute(&sql.text, &sql.binds, self.db.log).await?.rows_affected)
    }

    /// Increment a numeric column.
    pub async fn increment(&self, column: &str, by: impl Into<Value>) -> Result<u64> {
        self.adjust(column, "+", by.into()).await
    }

    /// Decrement a numeric column.
    pub async fn decrement(&self, column: &str, by: impl Into<Value>) -> Result<u64> {
        self.adjust(column, "-", by.into()).await
    }

    async fn adjust(&self, column: &str, sign: &str, by: Value) -> Result<u64> {
        self.check()?;
        if self.is_fixed(column) {
            return Err(Error::internal(format!("`{column}` chooses the rows this query on `{}` may change, so it can't change itself", self.table)));
        }
        let d = self.d();
        let c = d.quote_ident(column);
        let mut sql = self.new_sql().await?;
        sql.push(&format!("UPDATE {} SET {c} = {c} {sign} ", d.quote_ident(&self.table)));
        match by {
            // As a float, MySQL would calculate a `DECIMAL` with about 16 digits.
            Value::Float(f) if d == Dialect::MySql && fits_decimal(f) => {
                sql.push("CAST(");
                sql.bind(Value::Text(f.to_string()));
                sql.push(" AS DECIMAL(65,30))");
            }
            by => sql.bind_for(self.table_name(), column, by),
        }
        self.render_write_target(&mut sql)?;
        Ok(self.db.exec.execute(&sql.text, &sql.binds, self.db.log).await?.rows_affected)
    }

    /// Delete matching rows. Returns affected rows. Joins, `order_by`, `limit`
    /// and `offset` choose the rows, as in a select (MySQL: `order_by` and
    /// `limit` only).
    pub async fn delete(&self) -> Result<u64> {
        self.check()?;
        let d = self.d();
        let mut sql = self.new_sql().await?;
        sql.push(&format!("DELETE FROM {}", d.quote_ident(&self.table)));
        self.render_write_target(&mut sql)?;
        Ok(self.db.exec.execute(&sql.text, &sql.binds, self.db.log).await?.rows_affected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn qb(d: Dialect) -> QueryBuilder {
        let mut db = Db::disconnected("test");
        db.dialect = d;
        db.table("users")
    }

    #[test]
    fn select_sql() {
        let q = qb(Dialect::Postgres)
            .select(&["id", "name"])
            .where_("role", "admin")
            .or_where_op("age", ">", 30)
            .where_in("team_id", [1, 2])
            .where_null("deleted_at")
            .order_by_desc("id")
            .limit(5)
            .offset(10);
        let s = q.to_select_sql();
        assert_eq!(
            s.text,
            r#"SELECT "id", "name" FROM "users" WHERE "role" = $1 OR "age" > $2 AND "team_id" IN ($3, $4) AND "deleted_at" IS NULL ORDER BY "id" DESC LIMIT 5 OFFSET 10"#
        );
        assert_eq!(s.binds.len(), 4);
    }

    #[test]
    fn mysql_and_joins() {
        let s = qb(Dialect::MySql)
            .join("posts", "posts.user_id", "=", "users.id")
            .where_raw("score > ? OR vip = ?", [Value::Int(3), Value::Bool(true)])
            .to_select_sql();
        assert_eq!(s.text, "SELECT * FROM `users` INNER JOIN `posts` ON `posts`.`user_id` = `users`.`id` WHERE (score > ? OR vip = ?)");
    }

    #[test]
    fn sort_only_uses_allowed_columns() {
        let s = qb(Dialect::Sqlite).sort("-created_at, password_hash ,name", &["name", "created_at"]).to_select_sql();
        assert_eq!(s.text, "SELECT * FROM \"users\" ORDER BY \"created_at\" DESC, \"name\" ASC");
        let s = qb(Dialect::Sqlite).sort("", &["name"]).to_select_sql();
        assert_eq!(s.text, "SELECT * FROM \"users\"");
    }

    #[test]
    fn raw_question_marks_in_strings_are_not_placeholders() {
        let s = qb(Dialect::Postgres)
            .where_raw("note = 'why?' AND name = 'it''s?' AND id = ?", [Value::Int(5)])
            .where_raw("tags ?? 'rust' AND \"odd?\" = ?", [Value::Int(6)])
            .to_select_sql();
        assert_eq!(
            s.text,
            "SELECT * FROM \"users\" WHERE (note = 'why?' AND name = 'it''s?' AND id = $1) AND (tags ? 'rust' AND \"odd?\" = $2)"
        );
        assert_eq!(s.binds, vec![Value::Int(5), Value::Int(6)]);
    }

    #[test]
    fn groups_subqueries_having_unions_locks() {
        let posts = qb(Dialect::Postgres).sub("posts").select_raw("1", []).where_column("posts.user_id", "=", "users.id").where_("published", true);
        let s = qb(Dialect::Postgres)
            .where_("active", true)
            .where_group(|q| q.where_("role", "admin").or_where("role", "editor"))
            .where_exists(posts)
            .where_between("age", 18, 65)
            .where_in_query("team_id", qb(Dialect::Postgres).sub("teams").select(&["id"]).where_("paid", true))
            .group_by("role")
            .having("COUNT(*)", ">", 1)
            .union(qb(Dialect::Postgres).where_("id", 1))
            .lock_for_update()
            .to_select_sql();
        assert_eq!(
            s.text,
            r#"SELECT * FROM "users" WHERE "active" = $1 AND ("role" = $2 OR "role" = $3) AND EXISTS (SELECT 1 FROM "posts" WHERE "posts"."user_id" = "users"."id" AND "published" = $4) AND "age" BETWEEN $5 AND $6 AND "team_id" IN (SELECT "id" FROM "teams" WHERE "paid" = $7) GROUP BY "role" HAVING (COUNT(*) > $8) UNION SELECT * FROM "users" WHERE "id" = $9 FOR UPDATE"#
        );
        assert_eq!(s.binds.len(), 9);
    }

    #[test]
    fn a_limit_for_each_parent() {
        let q = qb(Dialect::Postgres).where_("active", true).order_by_desc("age").limit(3).offset(1);
        let mut sql = Sql::new(Dialect::Postgres, None);
        q.render_rows_per(&mut sql, "users.team_id");
        assert_eq!(
            sql.text,
            r#"SELECT * FROM (SELECT *, ROW_NUMBER() OVER (PARTITION BY "users"."team_id" ORDER BY "age" DESC) AS chy_row FROM "users" WHERE "active" = $1) AS chy_rows WHERE chy_row > 1 AND chy_row <= 4 ORDER BY chy_row"#
        );
    }

    #[test]
    fn qualified_columns() {
        let q = qb(Dialect::Sqlite).select(&["id", "name as label"]).where_group(|q| q.where_("a", 1).or_where("x.b", 2)).latest().qualified();
        assert_eq!(
            q.also_select(["users.id", "users.team_id"]).to_select_sql().text,
            r#"SELECT "users"."id", "users"."name" AS "label", "users"."team_id" FROM "users" WHERE ("users"."a" = ? OR "x"."b" = ?) ORDER BY "users"."created_at" DESC"#
        );
    }

    #[test]
    fn sub_selects() {
        let count = qb(Dialect::Sqlite).sub("posts").select_raw("COUNT(*)", []).where_column("posts.user_id", "=", "users.id");
        let s = qb(Dialect::Sqlite).select_sub(count, "posts_count").to_select_sql();
        assert_eq!(
            s.text,
            r#"SELECT "users".*, (SELECT COUNT(*) FROM "posts" WHERE "posts"."user_id" = "users"."id") AS "posts_count" FROM "users""#
        );
    }

    #[test]
    fn pg_casts() {
        let mut types = HashMap::new();
        let mut cols = HashMap::new();
        cols.insert("created_at".to_string(), "timestamptz".to_string());
        cols.insert("id".to_string(), "int8".to_string());
        cols.insert("tags".to_string(), "_text".to_string());
        types.insert("users".to_string(), Arc::new(cols));
        let mut sql = Sql::new(Dialect::Postgres, Some(Arc::new(types)));
        sql.bind_for("users", "created_at", Value::Text("2024-01-01T00:00:00Z".into()));
        sql.push(" ");
        sql.bind_for("users", "id", Value::Int(1));
        sql.push(" ");
        sql.bind_for("users", "users.id", Value::Null);
        sql.push(" ");
        sql.bind_for("users", "tags", Value::Text(r#"["a","b c"]"#.into()));
        assert_eq!(sql.text, r#"$1::"timestamptz" $2 $3::"int8" $4::"_text""#);
        assert_eq!(sql.binds[3], Value::Text(r#"{"a","b c"}"#.into()));
    }

    #[test]
    fn invalid_operator_is_reported() {
        let q = qb(Dialect::Sqlite).where_op("x", "; DROP TABLE", 1);
        assert!(q.check().is_err());
        let q = qb(Dialect::Sqlite).where_group(|q| q.where_op("x", "nope", 1));
        assert!(q.check().is_err());
    }

    #[test]
    fn null_equals_becomes_is_null() {
        let s = qb(Dialect::Sqlite).where_("x", None::<i64>).to_select_sql();
        assert!(s.text.ends_with("\"x\" IS NULL"));
    }

    #[test]
    fn when_conditional() {
        let s = qb(Dialect::Sqlite).when(false, |q| q.where_("a", 1)).when(true, |q| q.where_("b", 2)).to_select_sql();
        assert_eq!(s.text, r#"SELECT * FROM "users" WHERE "b" = ?"#);
    }
}
