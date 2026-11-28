//! The [`Model`] trait: models with relationships, scopes, hooks and mass-assignment rules.
//!
//! ```ignore
//! #[derive(Model, Serialize, Deserialize, Clone)]
//! #[model(timestamps, soft_deletes, fillable = "name, email")]
//! struct User {
//!     id: i64,
//!     name: String,
//!     email: String,
//!     created_at: Option<String>,
//!     updated_at: Option<String>,
//!     deleted_at: Option<String>,
//!     #[model(has_many)] #[serde(default)]
//!     posts: Vec<Post>,
//!     #[model(skip)] #[serde(default)]
//!     posts_count: Option<i64>,
//! }
//!
//! let users = User::query(&db)
//!     .with(&["posts.comments"])
//!     .with_count(&["posts"])
//!     .where_has("posts", |q| q.where_("published", true))
//!     .get()
//!     .await?;
//! ```

use crate::db::Db;
use crate::de::from_row;
use crate::query::{Page, QueryBuilder};
use crate::relation::{self, RelationDef};
use crate::value::Value;
use chyabrung_core::{Error, Result};
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::collections::HashMap;
use std::future::Future;
use std::marker::PhantomData;

/// Current UTC time as RFC 3339 text (the format used for timestamps).
pub fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// Lifecycle hooks and the global scope of a model.
///
/// `#[derive(Model)]` implements this with no-op defaults. To customize,
/// add `#[model(hooks)]` and implement it yourself:
///
/// ```ignore
/// #[derive(Model, Serialize, Deserialize)]
/// #[model(hooks)]
/// struct Post { id: i64, slug: String, title: String, published: bool }
///
/// impl ModelHooks for Post {
///     fn global_scope(q: QueryBuilder) -> QueryBuilder { q.where_("published", true) }
///     async fn creating(data: &mut serde_json::Value, _db: &Db) -> Result<()> {
///         if let Some(t) = data["title"].as_str() { data["slug"] = slugify(t).into(); }
///         Ok(())
///     }
/// }
/// ```
///
/// Returning `Err` from a `*ing` hook cancels the operation.
pub trait ModelHooks: Sized + Send + Sync {
    /// A condition added to every query of this model (see `without_global_scope`).
    fn global_scope(q: QueryBuilder) -> QueryBuilder {
        q
    }
    /// Before insert; may modify the data.
    fn creating(data: &mut serde_json::Value, db: &Db) -> impl Future<Output = Result<()>> + Send {
        let _ = (data, db);
        async { Ok(()) }
    }
    /// After insert.
    fn created(&self, db: &Db) -> impl Future<Output = Result<()>> + Send {
        let _ = db;
        async { Ok(()) }
    }
    /// Before update (via `save`); may modify the data.
    fn updating(data: &mut serde_json::Value, db: &Db) -> impl Future<Output = Result<()>> + Send {
        let _ = (data, db);
        async { Ok(()) }
    }
    /// After update.
    fn updated(&self, db: &Db) -> impl Future<Output = Result<()>> + Send {
        let _ = db;
        async { Ok(()) }
    }
    /// Before delete.
    fn deleting(&self, db: &Db) -> impl Future<Output = Result<()>> + Send {
        let _ = db;
        async { Ok(()) }
    }
    /// After delete.
    fn deleted(&self, db: &Db) -> impl Future<Output = Result<()>> + Send {
        let _ = db;
        async { Ok(()) }
    }
}

fn prepare_insert<M: Model>(value: &mut serde_json::Value) {
    if let Some(obj) = value.as_object_mut() {
        if M::TIMESTAMPS {
            let n = now();
            obj.entry("created_at").or_insert_with(|| n.clone().into());
            obj.entry("updated_at").or_insert_with(|| n.into());
        }
        obj.retain(|k, _| M::columns().is_empty() || M::columns().contains(&k.as_str()));
        if matches!(obj.get(M::PRIMARY_KEY), Some(serde_json::Value::Number(n)) if n.as_i64() == Some(0)) {
            obj.remove(M::PRIMARY_KEY);
        }
    }
}

/// Apply `FILLABLE` / `GUARDED` to user-supplied data.
fn mass_assign<M: Model>(value: &mut serde_json::Value) {
    if let Some(obj) = value.as_object_mut() {
        obj.retain(|k, _| !M::GUARDED.contains(&k.as_str()));
        if !M::FILLABLE.is_empty() {
            obj.retain(|k, _| M::FILLABLE.contains(&k.as_str()));
        }
    }
}

async fn insert_model<M: Model>(db: Db, mut value: serde_json::Value) -> Result<M> {
    prepare_insert::<M>(&mut value);
    M::creating(&mut value, &db).await?;
    let has_pk = value.get(M::PRIMARY_KEY).map(|v| !v.is_null()).unwrap_or(false);
    let qb = db.table(M::TABLE);
    let id: Value = if has_pk {
        qb.insert(&value).await?;
        Value::from_json(value.get(M::PRIMARY_KEY).cloned().unwrap_or_default())
    } else {
        Value::Int(qb.insert_get_key(&value, M::PRIMARY_KEY).await?)
    };
    let model = M::on(&db).with_trashed().without_global_scope().find(id).await?;
    model.created(&db).await?;
    Ok(model)
}

/// A database-backed model. Usually derived with `#[derive(Model)]`.
pub trait Model: ModelHooks + Serialize + DeserializeOwned + Send + Sync + Sized + 'static {
    /// Table name.
    const TABLE: &'static str;
    /// Primary key column.
    const PRIMARY_KEY: &'static str;
    /// Maintain `created_at` / `updated_at`.
    const TIMESTAMPS: bool = false;
    /// Use `deleted_at` soft deletes.
    const SOFT_DELETES: bool = false;
    /// Columns `create`/`fill` accept from user data (empty = all columns).
    const FILLABLE: &'static [&'static str] = &[];
    /// Columns `create`/`fill` never accept from user data.
    const GUARDED: &'static [&'static str] = &[];
    /// The value stored in `*_type` columns of polymorphic relations.
    const MORPH_NAME: &'static str = Self::TABLE;
    /// Columns used by [`search`](Model::search) (`#[model(searchable = "title, body")]`).
    const SEARCHABLE: &'static [&'static str] = &[];

    /// Persisted column names.
    fn columns() -> &'static [&'static str];
    /// This instance's primary key value.
    fn primary_key_value(&self) -> Value;
    /// Declared relations (generated from `#[model(has_many)]`-style field attributes).
    fn relations() -> &'static [RelationDef] {
        &[]
    }

    /// Start a typed query on the [current database](Db::current):
    /// `Post::query().where_("published", true).latest().get().await?`.
    fn query() -> ModelQuery<Self> {
        Self::on(&current_db())
    }

    /// Start a typed query on a specific database (or transaction):
    /// `Post::on(&db).find(1).await?`.
    fn on(db: &Db) -> ModelQuery<Self> {
        ModelQuery {
            qb: db.table(Self::TABLE),
            db: db.clone(),
            with_trashed: false,
            no_global_scope: false,
            withs: Vec::new(),
            _m: PhantomData,
        }
    }

    /// Full-text search over [`SEARCHABLE`](Model::SEARCHABLE) columns,
    /// best matches first. Returns a query, so it chains:
    /// `Post::search("drum").where_("published", true).paginate(1, 20)`.
    /// The table needs a search index; see [`crate::search`].
    fn search(term: &str) -> ModelQuery<Self> {
        Self::query().search(term)
    }

    /// Find by primary key (404 if missing).
    fn find(id: impl Into<Value>) -> impl Future<Output = Result<Self>> + Send {
        let q = Self::query();
        let id = id.into();
        async move { q.find(id).await }
    }

    /// All rows.
    fn all() -> impl Future<Output = Result<Vec<Self>>> + Send {
        let q = Self::query();
        async move { q.get().await }
    }

    /// Insert a row from user data (respecting `FILLABLE`/`GUARDED`) and return the model.
    fn create<D: Serialize>(data: &D) -> impl Future<Output = Result<Self>> + Send {
        Self::query().create(data)
    }

    /// Insert without mass-assignment protection (trusted data only).
    fn force_create<D: Serialize>(data: &D) -> impl Future<Output = Result<Self>> + Send {
        Self::query().force_create(data)
    }

    /// Fill attributes from user data (respecting `FILLABLE`/`GUARDED`). Call `save` to persist.
    fn fill<D: Serialize>(&mut self, data: &D) -> Result<()> {
        let mut patch = serde_json::to_value(data)?;
        mass_assign::<Self>(&mut patch);
        let mut current = serde_json::to_value(&*self)?;
        if let (Some(cur), Some(p)) = (current.as_object_mut(), patch.as_object()) {
            for (k, v) in p {
                if k != Self::PRIMARY_KEY {
                    cur.insert(k.clone(), v.clone());
                }
            }
        }
        *self = serde_json::from_value(current)
            .map_err(|e| Error::unprocessable(format!("Invalid data for `{}`: {e}", Self::TABLE)))?;
        Ok(())
    }

    /// Persist changes to all columns of this instance (by primary key).
    fn save(&self) -> impl Future<Output = Result<()>> + Send {
        let db = current_db();
        async move { self.save_on(&db).await }
    }

    /// [`save`](Model::save) on a specific database (or transaction).
    fn save_on(&self, db: &Db) -> impl Future<Output = Result<()>> + Send {
        let db = db.clone();
        let pk = self.primary_key_value();
        let value = serde_json::to_value(self);
        async move {
            let mut value = value?;
            if let Some(obj) = value.as_object_mut() {
                obj.remove(Self::PRIMARY_KEY);
                obj.retain(|k, _| Self::columns().is_empty() || Self::columns().contains(&k.as_str()));
                if Self::TIMESTAMPS {
                    obj.insert("updated_at".into(), now().into());
                    obj.remove("created_at");
                }
            }
            Self::updating(&mut value, &db).await?;
            let n = db.table(Self::TABLE).where_(Self::PRIMARY_KEY, pk).update(&value).await?;
            if n == 0 {
                return Err(Error::not_found(format!("{} record no longer exists", Self::TABLE)));
            }
            self.updated(&db).await
        }
    }

    /// Delete this row (soft delete when enabled).
    fn delete(&self) -> impl Future<Output = Result<()>> + Send {
        let db = current_db();
        async move { self.delete_on(&db).await }
    }

    /// [`delete`](Model::delete) on a specific database (or transaction).
    fn delete_on(&self, db: &Db) -> impl Future<Output = Result<()>> + Send {
        let db = db.clone();
        let q = db.table(Self::TABLE).where_(Self::PRIMARY_KEY, self.primary_key_value());
        async move {
            self.deleting(&db).await?;
            if Self::SOFT_DELETES {
                q.update(&serde_json::json!({ "deleted_at": now() })).await?;
            } else {
                q.delete().await?;
            }
            self.deleted(&db).await
        }
    }

    /// Permanently delete this row, even with soft deletes.
    fn force_delete(&self) -> impl Future<Output = Result<()>> + Send {
        let db = current_db();
        async move { self.force_delete_on(&db).await }
    }

    /// [`force_delete`](Model::force_delete) on a specific database (or transaction).
    fn force_delete_on(&self, db: &Db) -> impl Future<Output = Result<()>> + Send {
        let db = db.clone();
        let q = db.table(Self::TABLE).where_(Self::PRIMARY_KEY, self.primary_key_value());
        async move {
            self.deleting(&db).await?;
            q.delete().await?;
            self.deleted(&db).await
        }
    }

    /// Undo a soft delete.
    fn restore(&self) -> impl Future<Output = Result<()>> + Send {
        let db = current_db();
        async move { self.restore_on(&db).await }
    }

    /// [`restore`](Model::restore) on a specific database (or transaction).
    fn restore_on(&self, db: &Db) -> impl Future<Output = Result<()>> + Send {
        let q = db.table(Self::TABLE).where_(Self::PRIMARY_KEY, self.primary_key_value());
        async move { q.update(&serde_json::json!({ "deleted_at": null })).await.map(|_| ()) }
    }

    /// Re-fetch this model from the database.
    fn refresh(&self) -> impl Future<Output = Result<Self>> + Send {
        let db = current_db();
        async move { self.refresh_on(&db).await }
    }

    /// [`refresh`](Model::refresh) on a specific database (or transaction).
    fn refresh_on(&self, db: &Db) -> impl Future<Output = Result<Self>> + Send {
        let q = Self::on(db).with_trashed().without_global_scope();
        let id = self.primary_key_value();
        async move { q.find(id).await }
    }

    /// One-to-many: rows of `R` whose `foreign_key` equals this model's key.
    fn has_many<R: Model>(&self, foreign_key: &str) -> ModelQuery<R> {
        R::query().where_(foreign_key, self.primary_key_value())
    }

    /// One-to-one: the first `R` whose `foreign_key` equals this model's key.
    fn has_one<R: Model>(&self, foreign_key: &str) -> impl Future<Output = Result<Option<R>>> + Send {
        let q = R::query().where_(foreign_key, self.primary_key_value());
        async move { q.first().await }
    }

    /// Inverse relation: the `R` referenced by a foreign key value of this model.
    fn belongs_to<R: Model>(&self, foreign_key_value: impl Into<Value>) -> impl Future<Output = Result<Option<R>>> + Send {
        let q = R::query().where_(R::PRIMARY_KEY, foreign_key_value);
        async move { q.first().await }
    }

    /// Many-to-many through a pivot table.
    ///
    /// `user.belongs_to_many::<Role>("role_user", "user_id", "role_id")`
    fn belongs_to_many<R: Model>(&self, pivot: &str, foreign_key: &str, related_key: &str) -> ModelQuery<R> {
        let related = format!("{}.{}", R::TABLE, R::PRIMARY_KEY);
        let mut q = R::query();
        q.qb = q
            .qb
            .select(&[&format!("{}.*", R::TABLE)])
            .join(pivot, &format!("{pivot}.{related_key}"), "=", &related)
            .where_(&format!("{pivot}.{foreign_key}"), self.primary_key_value());
        q
    }

    /// Polymorphic children: rows of `C` with `{name}_type = MORPH_NAME` and `{name}_id = key`.
    fn morph_many<C: Model>(&self, name: &str) -> ModelQuery<C> {
        C::query()
            .where_(&format!("{name}_type"), Self::MORPH_NAME)
            .where_(&format!("{name}_id"), self.primary_key_value())
    }

    /// Polymorphic parent: `P` if `morph_type` names it, otherwise `None`.
    ///
    /// `comment.morph_to::<Post>(&comment.commentable_type, comment.commentable_id)`
    fn morph_to<P: Model>(&self, morph_type: &str, id: impl Into<Value>) -> impl Future<Output = Result<Option<P>>> + Send {
        let matches = morph_type == P::MORPH_NAME;
        let q = P::query().where_(&format!("{}.{}", P::TABLE, P::PRIMARY_KEY), id);
        async move {
            if matches {
                q.first().await
            } else {
                Ok(None)
            }
        }
    }

    /// Eager-load a has-many relation for many parents in one query.
    /// Returns children grouped by the parent's primary key (as a string).
    fn load_many<R: Model>(parents: &[Self], foreign_key: &str) -> impl Future<Output = Result<HashMap<String, Vec<R>>>> + Send {
        let keys: Vec<Value> = parents.iter().map(Model::primary_key_value).collect();
        let q = R::query().where_in(foreign_key, keys);
        let fk = foreign_key.to_string();
        async move {
            let rows = q.builder().get_rows().await?;
            let mut out: HashMap<String, Vec<R>> = HashMap::new();
            for row in rows {
                let key = row.iter().find(|(k, _)| *k == fk).map(|(_, v)| v.key()).unwrap_or_default();
                let item: R = from_row(row).map_err(|e| Error::internal(format!("Failed to map `{}` row: {e}", R::TABLE)))?;
                out.entry(key).or_default().push(item);
            }
            Ok(out)
        }
    }
}

/// The [current database](Db::current), or a handle whose queries explain
/// why there is none.
fn current_db() -> Db {
    Db::current().unwrap_or_else(|e| Db::disconnected(e.message()))
}

/// A typed query for a [`Model`].
pub struct ModelQuery<M> {
    pub(crate) qb: QueryBuilder,
    db: Db,
    with_trashed: bool,
    no_global_scope: bool,
    withs: Vec<String>,
    _m: PhantomData<fn() -> M>,
}

impl<M> Clone for ModelQuery<M> {
    fn clone(&self) -> Self {
        Self {
            qb: self.qb.clone(),
            db: self.db.clone(),
            with_trashed: self.with_trashed,
            no_global_scope: self.no_global_scope,
            withs: self.withs.clone(),
            _m: PhantomData,
        }
    }
}

impl<M> std::fmt::Debug for ModelQuery<M> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.qb.fmt(f)
    }
}

macro_rules! forward {
    ($( $(#[$m:meta])* fn $name:ident($($arg:ident : $ty:ty),*) ; )*) => {
        $(
            $(#[$m])*
            pub fn $name(mut self, $($arg: $ty),*) -> Self {
                self.qb = self.qb.$name($($arg),*);
                self
            }
        )*
    };
}

impl<M: Model> ModelQuery<M> {
    forward! {
        /// See [`QueryBuilder::select`].
        fn select(columns: &[&str]);
        /// See [`QueryBuilder::where_op`].
        fn where_op(column: &str, op: &str, value: impl Into<Value>);
        /// See [`QueryBuilder::or_where`].
        fn or_where(column: &str, value: impl Into<Value>);
        /// See [`QueryBuilder::or_where_op`].
        fn or_where_op(column: &str, op: &str, value: impl Into<Value>);
        /// See [`QueryBuilder::where_null`].
        fn where_null(column: &str);
        /// See [`QueryBuilder::where_not_null`].
        fn where_not_null(column: &str);
        /// See [`QueryBuilder::where_like`].
        fn where_like(column: &str, pattern: impl Into<String>);
        /// See [`QueryBuilder::where_column`].
        fn where_column(a: &str, op: &str, b: &str);
        /// See [`QueryBuilder::where_between`].
        fn where_between(column: &str, low: impl Into<Value>, high: impl Into<Value>);
        /// See [`QueryBuilder::where_raw`].
        fn where_raw(sql: &str, binds: impl IntoIterator<Item = Value>);
        /// See [`QueryBuilder::where_exists`].
        fn where_exists(sub: QueryBuilder);
        /// See [`QueryBuilder::where_in_query`].
        fn where_in_query(column: &str, sub: QueryBuilder);
        /// See [`QueryBuilder::group_by`].
        fn group_by(column: &str);
        /// See [`QueryBuilder::having`].
        fn having(expr: &str, op: &str, value: impl Into<Value>);
        /// See [`QueryBuilder::distinct`].
        fn distinct();
        /// See [`QueryBuilder::order_by`].
        fn order_by(column: &str);
        /// See [`QueryBuilder::order_by_desc`].
        fn order_by_desc(column: &str);
        /// See [`QueryBuilder::order_by_raw`].
        fn order_by_raw(expr: &str);
        /// See [`QueryBuilder::sort`].
        fn sort(input: &str, allowed: &[&str]);
        /// See [`QueryBuilder::latest`].
        fn latest();
        /// See [`QueryBuilder::oldest`].
        fn oldest();
        /// See [`QueryBuilder::limit`].
        fn limit(n: u64);
        /// See [`QueryBuilder::offset`].
        fn offset(n: u64);
        /// See [`QueryBuilder::join`].
        fn join(table: &str, a: &str, op: &str, b: &str);
        /// See [`QueryBuilder::left_join`].
        fn left_join(table: &str, a: &str, op: &str, b: &str);
        /// See [`QueryBuilder::lock_for_update`].
        fn lock_for_update();
        /// See [`QueryBuilder::shared_lock`].
        fn shared_lock();
    }

    /// Full-text search over the model's [`SEARCHABLE`](Model::SEARCHABLE)
    /// columns, ordered by relevance. See [`Model::search`].
    pub fn search(mut self, term: &str) -> Self {
        self.qb = if M::SEARCHABLE.is_empty() {
            self.qb.with_error(format!(
                "{} has no searchable columns; add #[model(searchable = \"col1, col2\")]",
                M::TABLE
            ))
        } else {
            self.qb.search_by_key(M::PRIMARY_KEY, M::SEARCHABLE, term)
        };
        self
    }

    /// See [`QueryBuilder::where_`].
    pub fn where_(mut self, column: &str, value: impl Into<Value>) -> Self {
        self.qb = self.qb.where_(column, value);
        self
    }

    /// See [`QueryBuilder::where_in`].
    pub fn where_in<V: Into<Value>>(mut self, column: &str, values: impl IntoIterator<Item = V>) -> Self {
        self.qb = self.qb.where_in(column, values);
        self
    }

    /// See [`QueryBuilder::where_not_in`].
    pub fn where_not_in<V: Into<Value>>(mut self, column: &str, values: impl IntoIterator<Item = V>) -> Self {
        self.qb = self.qb.where_not_in(column, values);
        self
    }

    /// See [`QueryBuilder::where_group`].
    pub fn where_group(mut self, f: impl FnOnce(QueryBuilder) -> QueryBuilder) -> Self {
        self.qb = self.qb.where_group(f);
        self
    }

    /// See [`QueryBuilder::or_where_group`].
    pub fn or_where_group(mut self, f: impl FnOnce(QueryBuilder) -> QueryBuilder) -> Self {
        self.qb = self.qb.or_where_group(f);
        self
    }

    /// Apply a reusable query scope: `User::query(&db).scope(active).scope(admins)`
    /// where `fn active(q: ModelQuery<User>) -> ModelQuery<User>`.
    pub fn scope(self, f: impl FnOnce(Self) -> Self) -> Self {
        f(self)
    }

    /// Apply `f` only when `condition` holds.
    pub fn when(self, condition: bool, f: impl FnOnce(Self) -> Self) -> Self {
        if condition {
            f(self)
        } else {
            self
        }
    }

    /// Include soft-deleted rows.
    pub fn with_trashed(mut self) -> Self {
        self.with_trashed = true;
        self
    }

    /// Only soft-deleted rows.
    pub fn only_trashed(mut self) -> Self {
        self.with_trashed = true;
        self.qb = self.qb.where_not_null(&format!("{}.deleted_at", M::TABLE));
        self
    }

    /// Skip the model's [`ModelHooks::global_scope`].
    pub fn without_global_scope(mut self) -> Self {
        self.no_global_scope = true;
        self
    }

    /// Eager-load relations, including nested ones: `.with(&["posts", "posts.comments", "roles"])`.
    pub fn with(mut self, relations: &[&str]) -> Self {
        self.withs.extend(relations.iter().map(|r| r.to_string()));
        self
    }

    fn relation(&self, name: &str) -> Option<&'static RelationDef> {
        M::relations().iter().find(|r| r.name == name)
    }

    fn unknown_relation(&mut self, name: &str) {
        let known: Vec<&str> = M::relations().iter().map(|r| r.name).collect();
        self.qb = self.qb.clone().with_error(format!(
            "no relation `{name}` on `{}` (known: {}); declare it on a field, e.g. #[model(has_many)]",
            M::TABLE,
            if known.is_empty() { "none".to_string() } else { known.join(", ") }
        ));
    }

    /// Add `{relation}_count` columns (declare `#[model(skip)] #[serde(default)] posts_count: Option<i64>`).
    pub fn with_count(mut self, relations: &[&str]) -> Self {
        for name in relations {
            match self.relation(name) {
                Some(def) => {
                    let sub = relation::related_subquery(&self.qb, M::TABLE, M::MORPH_NAME, def).select_raw("COUNT(*)", []);
                    self.qb = self.qb.select_sub(sub, &format!("{name}_count"));
                }
                None => self.unknown_relation(name),
            }
        }
        self
    }

    fn push_has(mut self, name: &str, not: bool, or: bool, f: impl FnOnce(QueryBuilder) -> QueryBuilder) -> Self {
        match self.relation(name) {
            Some(def) => {
                let sub = f(relation::related_subquery(&self.qb, M::TABLE, M::MORPH_NAME, def).select_raw("1", []));
                self.qb = match (not, or) {
                    (false, false) => self.qb.where_exists(sub),
                    (false, true) => self.qb.or_where_exists(sub),
                    (true, _) => self.qb.where_not_exists(sub),
                };
            }
            None => self.unknown_relation(name),
        }
        self
    }

    /// Only rows with at least one related row matching `f`.
    pub fn where_has(self, relation: &str, f: impl FnOnce(QueryBuilder) -> QueryBuilder) -> Self {
        self.push_has(relation, false, false, f)
    }

    /// `OR` variant of [`where_has`](Self::where_has).
    pub fn or_where_has(self, relation: &str, f: impl FnOnce(QueryBuilder) -> QueryBuilder) -> Self {
        self.push_has(relation, false, true, f)
    }

    /// Only rows with no related row matching `f`.
    pub fn where_doesnt_have(self, relation: &str, f: impl FnOnce(QueryBuilder) -> QueryBuilder) -> Self {
        self.push_has(relation, true, false, f)
    }

    /// Only rows with at least one related row.
    pub fn has(self, relation: &str) -> Self {
        self.push_has(relation, false, false, |q| q)
    }

    /// Only rows with no related rows.
    pub fn doesnt_have(self, relation: &str) -> Self {
        self.push_has(relation, true, false, |q| q)
    }

    /// The underlying untyped builder (with global and soft-delete scopes applied).
    pub fn builder(&self) -> QueryBuilder {
        let mut q = self.qb.clone();
        if !self.no_global_scope {
            q = M::global_scope(q);
        }
        if M::SOFT_DELETES && !self.with_trashed {
            q = q.where_null(&format!("{}.deleted_at", M::TABLE));
        }
        q
    }

    async fn load(&self, q: QueryBuilder) -> Result<Vec<M>> {
        let mut rows = q.get_rows().await?;
        relation::load(&self.db, M::TABLE, M::MORPH_NAME, M::relations(), &mut rows, &self.withs).await?;
        rows.into_iter().map(|r| from_row(r).map_err(crate::db::row_err::<M>)).collect()
    }

    /// Fetch all.
    pub async fn get(&self) -> Result<Vec<M>> {
        self.load(self.builder()).await
    }
    /// Insert a row from user data (respecting `FILLABLE`/`GUARDED`) on this
    /// query's database: `Post::on(&db).create(&input)`.
    pub fn create<D: Serialize>(&self, data: &D) -> impl Future<Output = Result<M>> + Send {
        let db = self.db.clone();
        let value = serde_json::to_value(data);
        async move {
            let mut value = value?;
            mass_assign::<M>(&mut value);
            insert_model::<M>(db, value).await
        }
    }
    /// Insert without mass-assignment protection (trusted data only).
    pub fn force_create<D: Serialize>(&self, data: &D) -> impl Future<Output = Result<M>> + Send {
        let db = self.db.clone();
        let value = serde_json::to_value(data);
        async move { insert_model::<M>(db, value?).await }
    }
    /// Fetch the first.
    pub async fn first(&self) -> Result<Option<M>> {
        Ok(self.load(self.builder().limit(1)).await?.into_iter().next())
    }
    /// Fetch the first or 404.
    pub async fn first_or_fail(&self) -> Result<M> {
        self.first().await?.ok_or_else(|| Error::not_found(format!("No matching {}", singular(M::TABLE))))
    }
    /// Find by primary key or 404.
    pub async fn find(&self, id: impl Into<Value>) -> Result<M> {
        let id = id.into();
        let shown = id.to_string();
        let q = self.builder().where_(&format!("{}.{}", M::TABLE, M::PRIMARY_KEY), id).limit(1);
        self.load(q)
            .await?
            .into_iter()
            .next()
            .ok_or_else(|| Error::not_found(format!("{} {shown} not found", singular(M::TABLE))))
    }
    /// Find several by primary key.
    pub async fn find_many<V: Into<Value>>(&self, ids: impl IntoIterator<Item = V>) -> Result<Vec<M>> {
        self.load(self.builder().where_in(&format!("{}.{}", M::TABLE, M::PRIMARY_KEY), ids)).await
    }
    /// Count.
    pub async fn count(&self) -> Result<i64> {
        self.builder().count().await
    }
    /// Whether any row matches.
    pub async fn exists(&self) -> Result<bool> {
        self.builder().exists().await
    }
    /// Paginate (relations from `with` are loaded for the page).
    pub async fn paginate(&self, page: u64, per_page: u64) -> Result<Page<M>> {
        let per_page = per_page.clamp(1, 1000);
        let page = page.max(1);
        let total = self.builder().reorder().count().await?;
        let data = self.load(self.builder().limit(per_page).offset((page - 1) * per_page)).await?;
        let last_page = (total.max(0) as u64).div_ceil(per_page).max(1);
        Ok(Page { data, total, per_page, current_page: page, last_page })
    }
    /// Process all matching models in chunks, paging by primary key (stable and
    /// fast on big tables). Stops at the first error. Returns the total processed.
    pub async fn chunk<F, Fut>(&self, size: u64, mut f: F) -> Result<u64>
    where
        F: FnMut(Vec<M>) -> Fut,
        Fut: Future<Output = Result<()>>,
    {
        let size = size.max(1);
        let pk = format!("{}.{}", M::TABLE, M::PRIMARY_KEY);
        let mut last: Option<Value> = None;
        let mut total = 0;
        loop {
            let mut q = self.builder().reorder().order_by(&pk).limit(size);
            if let Some(l) = &last {
                q = q.where_op(&pk, ">", l.clone());
            }
            let items = self.load(q).await?;
            let n = items.len() as u64;
            if n == 0 {
                break;
            }
            last = items.last().map(Model::primary_key_value);
            total += n;
            f(items).await?;
            if n < size {
                break;
            }
        }
        Ok(total)
    }
    /// Update matching rows.
    pub async fn update(&self, data: &impl Serialize) -> Result<u64> {
        self.builder().update(data).await
    }
    /// Delete matching rows (soft when enabled). Hooks are not run for bulk deletes.
    pub async fn delete(&self) -> Result<u64> {
        if M::SOFT_DELETES {
            self.builder().update(&serde_json::json!({ "deleted_at": now() })).await
        } else {
            self.builder().delete().await
        }
    }
}

pub(crate) fn singular(table: &str) -> String {
    let t = table.strip_suffix("ies").map(|s| format!("{s}y")).or_else(|| table.strip_suffix('s').map(str::to_owned));
    let t = t.unwrap_or_else(|| table.to_string());
    let mut c = t.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => t,
    }
}
