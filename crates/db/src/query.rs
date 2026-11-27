//! The fluent, Eloquent-style query builder.

use crate::db::{row_err, Db};
use crate::de::{from_row, row_to_json};
use crate::dialect::{valid_operator, Dialect};
use crate::value::Value;
use chyabrung_core::{Error, Result};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone)]
enum Clause {
    Basic { or: bool, column: String, op: &'static str, value: Value },
    In { or: bool, column: String, values: Vec<Value>, not: bool },
    Null { or: bool, column: String, not: bool },
    Raw { or: bool, sql: String, binds: Vec<Value> },
}

/// SQL text with collected bindings.
#[derive(Debug, Clone)]
pub struct Sql {
    /// The SQL text in the target dialect.
    pub text: String,
    /// Bound values in order.
    pub binds: Vec<Value>,
    dialect: Dialect,
}

impl Sql {
    fn new(dialect: Dialect) -> Self {
        Self { text: String::new(), binds: Vec::new(), dialect }
    }
    fn push(&mut self, s: &str) {
        self.text.push_str(s);
    }
    fn bind(&mut self, v: Value) {
        self.binds.push(v);
        let p = self.dialect.placeholder(self.binds.len());
        self.text.push_str(&p);
    }
    fn push_raw_with_binds(&mut self, sql: &str, binds: &[Value]) {
        let mut it = binds.iter();
        for c in sql.chars() {
            if c == '?' {
                match it.next() {
                    Some(v) => self.bind(v.clone()),
                    None => self.text.push('?'),
                }
            } else {
                self.text.push(c);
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

impl<T> Page<T> {
    /// Whether there is a next page.
    pub fn has_more(&self) -> bool {
        self.current_page < self.last_page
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
///     .where_op("age", ">=", 18)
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
    distinct: bool,
    joins: Vec<(String, String, String, &'static str, String)>,
    wheres: Vec<Clause>,
    groups: Vec<String>,
    orders: Vec<(String, bool)>,
    limit: Option<u64>,
    offset: Option<u64>,
    error: Option<String>,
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
            distinct: false,
            joins: Vec::new(),
            wheres: Vec::new(),
            groups: Vec::new(),
            orders: Vec::new(),
            limit: None,
            offset: None,
            error: None,
        }
    }

    fn d(&self) -> Dialect {
        self.db.dialect
    }

    /// Columns to select (default `*`).
    pub fn select(mut self, columns: &[&str]) -> Self {
        self.columns = columns.iter().map(|c| c.to_string()).collect();
        self
    }

    /// `SELECT DISTINCT`.
    pub fn distinct(mut self) -> Self {
        self.distinct = true;
        self
    }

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
            None => self.error = Some(format!("Invalid SQL operator `{op}`")),
        }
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

    /// `WHERE column NOT IN (...)`.
    pub fn where_not_in<V: Into<Value>>(mut self, column: &str, values: impl IntoIterator<Item = V>) -> Self {
        let values = values.into_iter().map(Into::into).collect();
        self.wheres.push(Clause::In { or: false, column: column.into(), values, not: true });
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

    fn push_join(&mut self, kind: &str, table: &str, a: &str, op: &str, b: &str) {
        match valid_operator(op) {
            Some(op) => self.joins.push((kind.into(), table.into(), a.into(), op, b.into())),
            None => self.error = Some(format!("Invalid join operator `{op}`")),
        }
    }

    /// `GROUP BY`.
    pub fn group_by(mut self, column: &str) -> Self {
        self.groups.push(column.into());
        self
    }

    /// `ORDER BY column ASC`.
    pub fn order_by(mut self, column: &str) -> Self {
        self.orders.push((column.into(), false));
        self
    }

    /// `ORDER BY column DESC`.
    pub fn order_by_desc(mut self, column: &str) -> Self {
        self.orders.push((column.into(), true));
        self
    }

    /// Newest first by `created_at`.
    pub fn latest(self) -> Self {
        self.order_by_desc("created_at")
    }

    /// `LIMIT n`.
    pub fn limit(mut self, n: u64) -> Self {
        self.limit = Some(n);
        self
    }

    /// Alias of [`limit`](Self::limit).
    pub fn take(self, n: u64) -> Self {
        self.limit(n)
    }

    /// `OFFSET n`.
    pub fn offset(mut self, n: u64) -> Self {
        self.offset = Some(n);
        self
    }

    /// Alias of [`offset`](Self::offset).
    pub fn skip(self, n: u64) -> Self {
        self.offset(n)
    }

    /// Whether this query has any `WHERE` clause.
    pub fn has_wheres(&self) -> bool {
        !self.wheres.is_empty()
    }

    fn check(&self) -> Result<()> {
        match &self.error {
            Some(e) => Err(Error::internal(format!("Invalid query on `{}`: {e}", self.table))),
            None => Ok(()),
        }
    }

    fn render_wheres(&self, sql: &mut Sql) {
        if self.wheres.is_empty() {
            return;
        }
        sql.push(" WHERE ");
        let d = self.d();
        for (i, w) in self.wheres.iter().enumerate() {
            let or = match w {
                Clause::Basic { or, .. } | Clause::In { or, .. } | Clause::Null { or, .. } | Clause::Raw { or, .. } => *or,
            };
            if i > 0 {
                sql.push(if or { " OR " } else { " AND " });
            }
            match w {
                Clause::Basic { column, op, value, .. } => {
                    sql.push(&d.quote_ident(column));
                    sql.push(&format!(" {op} "));
                    sql.bind(value.clone());
                }
                Clause::In { column, values, not, .. } => {
                    if values.is_empty() {
                        sql.push(if *not { "1 = 1" } else { "1 = 0" });
                        continue;
                    }
                    sql.push(&d.quote_ident(column));
                    sql.push(if *not { " NOT IN (" } else { " IN (" });
                    for (j, v) in values.iter().enumerate() {
                        if j > 0 {
                            sql.push(", ");
                        }
                        sql.bind(v.clone());
                    }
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
            }
        }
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
    }

    /// Render the `SELECT` statement (for debugging and tests).
    pub fn to_select_sql(&self) -> Sql {
        let d = self.d();
        let mut sql = Sql::new(d);
        sql.push("SELECT ");
        if self.distinct {
            sql.push("DISTINCT ");
        }
        if self.columns.is_empty() {
            sql.push("*");
        } else {
            let c: Vec<String> = self.columns.iter().map(|c| d.quote_ident(c)).collect();
            sql.push(&c.join(", "));
        }
        self.render_from(&mut sql);
        if !self.orders.is_empty() {
            let o: Vec<String> = self
                .orders
                .iter()
                .map(|(c, desc)| format!("{} {}", d.quote_ident(c), if *desc { "DESC" } else { "ASC" }))
                .collect();
            sql.push(&format!(" ORDER BY {}", o.join(", ")));
        }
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
        sql
    }

    // ---- terminal operations ----------------------------------------------

    /// Fetch all matching rows as `T`.
    pub async fn get<T: DeserializeOwned>(&self) -> Result<Vec<T>> {
        self.check()?;
        let sql = self.to_select_sql();
        let rows = self.db.exec.fetch(&sql.text, &sql.binds, self.db.log).await?;
        rows.into_iter().map(|r| from_row(r).map_err(row_err::<T>)).collect()
    }

    pub(crate) async fn get_rows(&self) -> Result<Vec<crate::de::Row>> {
        self.check()?;
        let sql = self.to_select_sql();
        self.db.exec.fetch(&sql.text, &sql.binds, self.db.log).await
    }

    /// Fetch rows as JSON objects.
    pub async fn get_json(&self) -> Result<Vec<serde_json::Value>> {
        self.check()?;
        let sql = self.to_select_sql();
        let rows = self.db.exec.fetch(&sql.text, &sql.binds, self.db.log).await?;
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
        let shown = id.to_string();
        self.clone()
            .where_(column, id)
            .first()
            .await?
            .ok_or_else(|| Error::not_found(format!("Record {shown} not found in `{}`", self.table)))
    }

    /// Count matching rows.
    pub async fn count(&self) -> Result<i64> {
        self.aggregate("COUNT(*)").await.map(|v| v.unwrap_or(0))
    }

    /// Whether any row matches.
    pub async fn exists(&self) -> Result<bool> {
        Ok(self.clone().limit(1).get::<serde_json::Value>().await?.into_iter().next().is_some())
    }

    /// `SUM(column)`.
    pub async fn sum(&self, column: &str) -> Result<f64> {
        let c = self.d().quote_ident(column);
        self.aggregate::<f64>(&format!("SUM({c})")).await.map(|v| v.unwrap_or(0.0))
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
        let mut sql = Sql::new(self.d());
        sql.push(&format!("SELECT {expr} AS aggregate"));
        self.render_from(&mut sql);
        let rows = self.db.exec.fetch(&sql.text, &sql.binds, self.db.log).await?;
        match rows.into_iter().next() {
            Some(row) => from_row::<Option<T>>(row).map_err(row_err::<T>),
            None => Ok(None),
        }
    }

    /// Fetch a single column's values.
    pub async fn pluck<T: DeserializeOwned>(&self, column: &str) -> Result<Vec<T>> {
        self.clone().select(&[column]).get().await
    }

    /// Paginate results (`page` is 1-based).
    pub async fn paginate<T: DeserializeOwned>(&self, page: u64, per_page: u64) -> Result<Page<T>> {
        let per_page = per_page.clamp(1, 1000);
        let page = page.max(1);
        let mut counter = self.clone();
        counter.orders.clear();
        let total = counter.count().await?;
        let data = self.clone().limit(per_page).offset((page - 1) * per_page).get().await?;
        let last_page = (total.max(0) as u64).div_ceil(per_page);
        Ok(Page { data, total, per_page, current_page: page, last_page: last_page.max(1) })
    }

    fn object(data: &impl Serialize) -> Result<Vec<(String, Value)>> {
        match serde_json::to_value(data)? {
            serde_json::Value::Object(map) => Ok(map.into_iter().map(|(k, v)| (k, Value::from_json(v))).collect()),
            other => Err(Error::internal(format!("Expected a struct or JSON object to insert/update, got {other}"))),
        }
    }

    fn insert_sql(&self, cols: &[(String, Value)]) -> Sql {
        let d = self.d();
        let mut sql = Sql::new(d);
        sql.push(&format!("INSERT INTO {} (", d.quote_ident(&self.table)));
        let names: Vec<String> = cols.iter().map(|(k, _)| d.quote_ident(k)).collect();
        sql.push(&names.join(", "));
        sql.push(") VALUES (");
        for (i, (_, v)) in cols.iter().enumerate() {
            if i > 0 {
                sql.push(", ");
            }
            sql.bind(v.clone());
        }
        sql.push(")");
        sql
    }

    /// Insert a row from any `Serialize` struct or JSON object. Returns affected rows.
    pub async fn insert(&self, data: &impl Serialize) -> Result<u64> {
        self.check()?;
        let cols = Self::object(data)?;
        let sql = self.insert_sql(&cols);
        Ok(self.db.exec.execute(&sql.text, &sql.binds, self.db.log).await?.rows_affected())
    }

    /// Insert several rows.
    pub async fn insert_many<T: Serialize>(&self, rows: &[T]) -> Result<u64> {
        let mut n = 0;
        for r in rows {
            n += self.insert(r).await?;
        }
        Ok(n)
    }

    /// Insert a row and return the new `id`. Fields that are `null` are skipped
    /// so auto-increment ids are generated.
    pub async fn insert_get_id(&self, data: &impl Serialize) -> Result<i64> {
        self.insert_get_key(data, "id").await
    }

    pub(crate) async fn insert_get_key(&self, data: &impl Serialize, pk: &str) -> Result<i64> {
        self.check()?;
        let cols: Vec<(String, Value)> = Self::object(data)?.into_iter().filter(|(_, v)| !v.is_null()).collect();
        let mut sql = self.insert_sql(&cols);
        if matches!(self.d(), Dialect::Postgres | Dialect::Sqlite) {
            sql.push(&format!(" RETURNING {}", self.d().quote_ident(pk)));
            let rows = self.db.exec.fetch(&sql.text, &sql.binds, self.db.log).await?;
            let row = rows.into_iter().next().ok_or_else(|| Error::internal("INSERT ... RETURNING returned no row"))?;
            return from_row::<i64>(row).map_err(row_err::<i64>);
        }
        let res = self.db.exec.execute(&sql.text, &sql.binds, self.db.log).await?;
        res.last_insert_id()
            .ok_or_else(|| Error::internal("The database did not report the inserted id"))
    }

    /// Update matching rows with the given fields. Returns affected rows.
    pub async fn update(&self, data: &impl Serialize) -> Result<u64> {
        self.check()?;
        let cols = Self::object(data)?;
        if cols.is_empty() {
            return Ok(0);
        }
        let d = self.d();
        let mut sql = Sql::new(d);
        sql.push(&format!("UPDATE {} SET ", d.quote_ident(&self.table)));
        for (i, (k, v)) in cols.into_iter().enumerate() {
            if i > 0 {
                sql.push(", ");
            }
            sql.push(&format!("{} = ", d.quote_ident(&k)));
            sql.bind(v);
        }
        self.render_wheres(&mut sql);
        Ok(self.db.exec.execute(&sql.text, &sql.binds, self.db.log).await?.rows_affected())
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
        let d = self.d();
        let c = d.quote_ident(column);
        let mut sql = Sql::new(d);
        sql.push(&format!("UPDATE {} SET {c} = {c} {sign} ", d.quote_ident(&self.table)));
        sql.bind(by);
        self.render_wheres(&mut sql);
        Ok(self.db.exec.execute(&sql.text, &sql.binds, self.db.log).await?.rows_affected())
    }

    /// Delete matching rows. Returns affected rows.
    pub async fn delete(&self) -> Result<u64> {
        self.check()?;
        let d = self.d();
        let mut sql = Sql::new(d);
        sql.push(&format!("DELETE FROM {}", d.quote_ident(&self.table)));
        self.render_wheres(&mut sql);
        Ok(self.db.exec.execute(&sql.text, &sql.binds, self.db.log).await?.rows_affected())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn invalid_operator_is_reported() {
        let q = qb(Dialect::Sqlite).where_op("x", "; DROP TABLE", 1);
        assert!(q.check().is_err());
    }

    #[test]
    fn null_equals_becomes_is_null() {
        let s = qb(Dialect::Sqlite).where_("x", None::<i64>).to_select_sql();
        assert!(s.text.ends_with("\"x\" IS NULL"));
    }
}
