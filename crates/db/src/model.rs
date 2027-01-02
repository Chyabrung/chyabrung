//! The [`Model`] trait: models with relationships, scopes, hooks and mass-assignment rules.
//!
//! ```ignore
//! #[model(fillable = ["name", "email"])]
//! pub struct User {
//!     pub id: i64,
//!     pub name: String,
//!     pub email: String,
//!     pub created_at: Option<String>,   // created_at + updated_at: filled for you
//!     pub updated_at: Option<String>,
//!     pub deleted_at: Option<String>,   // deleted_at: soft deletes
//!
//!     #[has_many]
//!     pub posts: Vec<Post>,
//!     pub posts_count: Option<i64>,     // filled by `.with_count(&["posts"])`
//! }
//!
//! let users = User::with(&["posts.comments"])
//!     .with_count(&["posts"])
//!     .where_has("posts", |q| q.where_("published", true))
//!     .get()
//!     .await?;
//! let drafts = user.posts().where_("published", false).get().await?;
//! ```

use crate::db::Db;
use crate::query::{no_such_key, Page, QueryBuilder};
use crate::relation::{self, Load, LoadRelations, RelationDef};
use crate::tenant;
use crate::value::Value;
use chyabrung_core::str::Str;
use chyabrung_core::{Error, Result};
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::collections::HashSet;
use std::future::Future;
use std::marker::PhantomData;

/// The longest slug `unique_slug` makes, before the number: it fits a `string` column (255).
const MAX_SLUG: usize = 200;

/// Current UTC time as RFC 3339 text (the format used for timestamps).
pub(crate) fn now() -> String {
    chyabrung_core::now().to_string()
}

/// Lifecycle hooks and the global scope of a model.
///
/// `#[model]` implements this with no-op defaults. To customize,
/// write `#[model(hooks)]` and implement it yourself:
///
/// ```ignore
/// #[model(hooks)]
/// pub struct Post { pub id: i64, pub slug: String, pub title: String, pub published: bool }
///
/// impl ModelHooks for Post {
///     fn global_scope(q: QueryBuilder) -> QueryBuilder { q.where_("published", true) }
///     async fn creating(data: &mut serde_json::Value, db: &Db) -> Result<()> {
///         let title = data["title"].as_str().unwrap_or_default().to_string();
///         data["slug"] = Post::on(db).unique_slug(&title).await?.into();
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
    /// Before update (via `save` or `edit`); may modify the data.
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
            for col in ["created_at", "updated_at"] {
                if obj.get(col).is_none_or(serde_json::Value::is_null) {
                    obj.insert(col.into(), n.clone().into());
                }
            }
        }
        obj.retain(|k, _| M::columns().is_empty() || M::columns().contains(&k.as_str()));
        if matches!(obj.get(M::PRIMARY_KEY), Some(serde_json::Value::Number(n)) if n.as_i64() == Some(0)) {
            obj.remove(M::PRIMARY_KEY);
        }
    }
}

/// Apply `FILLABLE` / `GUARDED` to user-supplied data. The columns the
/// framework fills (`created_at`, `updated_at`, `deleted_at`) are never taken
/// from user data.
fn mass_assign<M: Model>(value: &mut serde_json::Value) {
    if let Some(obj) = value.as_object_mut() {
        if M::TIMESTAMPS {
            obj.remove("created_at");
            obj.remove("updated_at");
        }
        if M::SOFT_DELETES {
            obj.remove("deleted_at");
        }
        // A chosen number would collide with one the database gives out later.
        if M::AUTO_KEY && !M::FILLABLE.contains(&M::PRIMARY_KEY) {
            obj.remove(M::PRIMARY_KEY);
        }
        obj.retain(|k, _| !M::GUARDED.contains(&k.as_str()));
        if !M::FILLABLE.is_empty() {
            obj.retain(|k, _| M::FILLABLE.contains(&k.as_str()));
        }
    }
}

fn fill_relation_keys(value: &mut serde_json::Value, keys: Vec<(String, serde_json::Value)>) {
    if let Some(obj) = value.as_object_mut() {
        for (k, v) in keys {
            obj.insert(k, v);
        }
    }
}

/// Insert a row and return its key.
async fn insert_row<M: Model>(db: &Db, value: &serde_json::Value) -> Result<Value> {
    let qb = tenant::scope(db.table(M::TABLE), M::columns()).holding(M::BYTES, M::JSON);
    match value.get(M::PRIMARY_KEY).filter(|key| !key.is_null()) {
        Some(key) => qb.insert(value).await.map(|_| Value::from_json(key.clone())),
        None => qb.insert_get_key(value, M::PRIMARY_KEY).await,
    }
}

/// Insert a row, and link it when `query` is a many-to-many relation.
async fn insert_model<M: Model>(query: ModelQuery<M>, mut value: serde_json::Value) -> Result<M> {
    let db = query.db.clone();
    prepare_insert::<M>(&mut value);
    M::creating(&mut value, &db).await?;
    let id = if query.pivot.is_some() {
        db.transaction(|tx| async {
            let id = insert_row::<M>(&tx, &value).await?;
            query.in_db(tx).attach(id.clone()).await?;
            Ok(id)
        })
        .await?
    } else {
        insert_row::<M>(&db, &value).await?
    };
    let model = M::on(&db).with_trashed().without_global_scope().find(id.clone()).await?;
    // Not in a transaction: a job that the hook sends could run before the row is there.
    if let Err(e) = model.created(&db).await {
        let undo = async {
            if query.pivot.is_some() {
                query.detach(id.clone()).await?;
            }
            db.table(M::TABLE).where_(M::PRIMARY_KEY, id.clone()).delete().await
        };
        if let Err(undo) = undo.await {
            tracing::error!("`created` of `{}` failed, and row {id} could not be removed: {undo}", M::TABLE);
        }
        return Err(e);
    }
    Ok(model)
}

fn edit_model<'a, M, F>(model: &'a mut M, db: Db, change: F) -> impl Future<Output = Result<()>> + Send + use<'a, M, F>
where
    M: Model,
    F: FnOnce(&mut M) -> Result<()>,
{
    let pk = model.primary_key_value();
    let before = model.stored();
    let changed = change(model);
    let model = &*model;
    async move {
        let before = before?;
        changed?;
        if model.primary_key_value() != pk {
            return Err(Error::internal(format!("`edit` can't change the `{}` of a row in `{}`", M::PRIMARY_KEY, M::TABLE)));
        }
        let mut value = model.stored()?;
        let only_changed = |value: &mut serde_json::Value| {
            if let Some(obj) = value.as_object_mut() {
                obj.retain(|k, v| (M::columns().is_empty() || M::columns().contains(&k.as_str())) && before.get(k) != Some(v));
            }
            value.as_object().is_some_and(|obj| !obj.is_empty())
        };
        if !only_changed(&mut value.clone()) {
            return Ok(());
        }
        if let Some(obj) = value.as_object_mut() {
            obj.remove(M::PRIMARY_KEY);
            if M::TIMESTAMPS {
                obj.insert("updated_at".into(), now().into());
            }
        }
        // The hook sees every column, as with `save`.
        M::updating(&mut value, &db).await?;
        // Also when both changes are in one second, and the time looks the same.
        let time = value.get("updated_at").cloned();
        only_changed(&mut value);
        if let (true, Some(time)) = (M::TIMESTAMPS, time) {
            value["updated_at"] = time;
        }
        model.update_row(&db, pk, &value).await
    }
}

/// A database-backed model. Write `#[model]` on a struct to make one.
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
    /// Columns used by [`search`](Model::search) (`#[model(searchable = ["title", "body"])]`).
    const SEARCHABLE: &'static [&'static str] = &[];

    /// Persisted column names.
    fn columns() -> &'static [&'static str];
    /// The columns of type `Vec<u8>`.
    #[doc(hidden)]
    const BYTES: &'static [&'static str] = &[];
    /// The columns of type `serde_json::Value`: also a plain text in them is JSON.
    #[doc(hidden)]
    const JSON: &'static [&'static str] = &[];
    /// Whether the database counts up the primary key.
    #[doc(hidden)]
    const AUTO_KEY: bool = false;
    /// Every field, also what `#[serde(skip_serializing)]` leaves out of JSON:
    /// hidden from visitors, but still saved.
    #[doc(hidden)]
    fn stored(&self) -> Result<serde_json::Value> {
        Ok(serde_json::to_value(self)?)
    }
    /// This instance's primary key value.
    fn primary_key_value(&self) -> Value;
    /// A primary key read from text (a URL, a logged-in user's id), or `None`
    /// when it cannot be one, like `abc` for a number.
    fn parse_key(raw: &str) -> Option<Value> {
        Some(raw.parse::<i64>().map(Value::Int).unwrap_or_else(|_| Value::from(raw)))
    }
    /// Declared relations (generated from `#[has_many]`-style field attributes).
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
            qb: db.table(Self::TABLE).holding(Self::BYTES, Self::JSON),
            db: db.clone(),
            with_trashed: false,
            no_global_scope: false,
            withs: Vec::new(),
            relation_keys: Vec::new(),
            pivot: None,
            _m: PhantomData,
        }
    }

    /// Start a query that also loads relations: `Post::with(&["author", "comments"]).get().await?`
    /// fills `post.author` and `post.comments`. Nested: `"comments.author"`.
    fn with(relations: &[&str]) -> ModelQuery<Self> {
        Self::query().with(relations)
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

    /// A slug for `text` that no other row has in its `slug` column:
    /// `Post::unique_slug("Hello World").await?` is `hello-world`, then `hello-world-2`.
    /// Keep the column `.unique()`: two requests at the same moment can get the same slug.
    fn unique_slug(text: &str) -> impl Future<Output = Result<String>> + Send {
        let q = Self::query();
        let text = text.to_string();
        async move { q.unique_slug(&text).await }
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
        let mut current = self.stored()?;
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

    /// Change some fields and save only those:
    ///
    /// ```ignore
    /// post.edit(|p| p.fill(&input)).await?;
    /// post.edit(|p| {
    ///     p.published = true;
    ///     Ok(())
    /// })
    /// .await?;
    /// ```
    ///
    /// What another request saved in the other columns since this model was
    /// loaded stays. Nothing is sent when nothing changed, or when `change`
    /// returns an error. To count up, use
    /// [`increment`](QueryBuilder::increment): the database adds the numbers.
    fn edit<F>(&mut self, change: F) -> impl Future<Output = Result<()>> + Send
    where
        F: FnOnce(&mut Self) -> Result<()>,
    {
        let db = current_db();
        edit_model(self, db, change)
    }

    /// [`edit`](Model::edit) on a specific database (or transaction).
    fn edit_on<F>(&mut self, db: &Db, change: F) -> impl Future<Output = Result<()>> + Send
    where
        F: FnOnce(&mut Self) -> Result<()>,
    {
        edit_model(self, db.clone(), change)
    }

    /// Write `value` to the row with key `pk`, or fail with `404`.
    #[doc(hidden)]
    fn update_row(&self, db: &Db, pk: Value, value: &serde_json::Value) -> impl Future<Output = Result<()>> + Send {
        async move {
            let rows = tenant::scope(db.table(Self::TABLE), Self::columns()).holding(Self::BYTES, Self::JSON);
            let n = rows.where_(Self::PRIMARY_KEY, pk).update(value).await?;
            if n == 0 {
                return Err(Error::not_found(format!("{} record no longer exists", Self::TABLE)));
            }
            self.updated(db).await
        }
    }

    /// Write every column of this instance (by primary key), also the ones you
    /// did not change: what another request saved in them since this model was
    /// loaded is lost. [`edit`](Model::edit) writes only what you change.
    /// `deleted_at` stays as it is; use [`delete`](Model::delete) and
    /// [`restore`](Model::restore).
    fn save(&self) -> impl Future<Output = Result<()>> + Send {
        let db = current_db();
        async move { self.save_on(&db).await }
    }

    /// [`save`](Model::save) on a specific database (or transaction).
    fn save_on(&self, db: &Db) -> impl Future<Output = Result<()>> + Send {
        let db = db.clone();
        let pk = self.primary_key_value();
        let value = self.stored();
        async move {
            let mut value = value?;
            if let Some(obj) = value.as_object_mut() {
                obj.remove(Self::PRIMARY_KEY);
                obj.retain(|k, _| Self::columns().is_empty() || Self::columns().contains(&k.as_str()));
                if Self::TIMESTAMPS {
                    obj.insert("updated_at".into(), now().into());
                    obj.remove("created_at");
                }
                if Self::SOFT_DELETES {
                    obj.remove("deleted_at");
                }
            }
            Self::updating(&mut value, &db).await?;
            self.update_row(&db, pk, &value).await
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
        let q = tenant::scope(db.table(Self::TABLE), Self::columns()).where_(Self::PRIMARY_KEY, self.primary_key_value());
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
        let q = tenant::scope(db.table(Self::TABLE), Self::columns()).where_(Self::PRIMARY_KEY, self.primary_key_value());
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
        let q = tenant::scope(db.table(Self::TABLE), Self::columns()).where_(Self::PRIMARY_KEY, self.primary_key_value());
        async move { q.update(&serde_json::json!({ "deleted_at": null })).await.map(|_| ()) }
    }

    /// Load relations on a model you already have:
    /// `post.load(&["author", "comments"]).await?` fills `post.author` and
    /// `post.comments`. Nested: `"comments.author"`.
    fn load(&mut self, relations: &[&str]) -> impl Future<Output = Result<()>> + Send {
        let db = current_db();
        async move { self.load_on(&db, relations).await }
    }

    /// [`load`](Model::load) on a specific database (or transaction).
    fn load_on(&mut self, db: &Db, relations: &[&str]) -> impl Future<Output = Result<()>> + Send {
        let db = db.clone();
        let loads: Vec<Load> = relations.iter().map(|r| Load::all(r)).collect();
        async move { relation::load_all(&db, std::slice::from_mut(self), &loads, false).await }
    }

    /// Load only the relations that are still empty:
    /// `post.load_missing(&["author", "comments.author"]).await?`.
    fn load_missing(&mut self, relations: &[&str]) -> impl Future<Output = Result<()>> + Send {
        let db = current_db();
        async move { self.load_missing_on(&db, relations).await }
    }

    /// [`load_missing`](Model::load_missing) on a specific database (or transaction).
    fn load_missing_on(&mut self, db: &Db, relations: &[&str]) -> impl Future<Output = Result<()>> + Send {
        LoadRelations::load_missing_on(std::slice::from_mut(self), db, relations)
    }

    /// Load the rows of a relation that `f` chooses:
    /// `post.load_query("comments", |q| q.latest().limit(3)).await?`.
    fn load_query(&mut self, relation: &str, f: impl FnOnce(QueryBuilder) -> QueryBuilder) -> impl Future<Output = Result<()>> + Send {
        LoadRelations::load_query(std::slice::from_mut(self), relation, f)
    }

    /// [`load_query`](Model::load_query) on a specific database (or transaction).
    fn load_query_on(&mut self, db: &Db, relation: &str, f: impl FnOnce(QueryBuilder) -> QueryBuilder) -> impl Future<Output = Result<()>> + Send {
        LoadRelations::load_query_on(std::slice::from_mut(self), db, relation, f)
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
}

/// The pivot table of a many-to-many relation query.
#[derive(Debug, Clone)]
struct Pivot {
    table: String,
    parent_column: String,
    related_column: String,
    parent: Value,
}

impl Pivot {
    /// The row that links `id` to the parent.
    fn row(&self, id: &Value) -> serde_json::Value {
        serde_json::json!({ &self.parent_column: self.parent.to_json(), &self.related_column: id.to_json() })
    }
}

/// A key to compare: a database may write a UUID in other letters than you do.
fn link_key(id: &Value) -> String {
    id.as_text().and_then(|text| sqlx::types::Uuid::parse_str(text).ok()).map_or_else(|| id.key(), |uuid| uuid.to_string())
}

/// The [current database](Db::current), or a handle whose queries explain
/// why there is none.
pub(crate) fn current_db() -> Db {
    Db::current().unwrap_or_else(|e| Db::disconnected(e.message()))
}

/// A typed query for a [`Model`].
pub struct ModelQuery<M> {
    pub(crate) qb: QueryBuilder,
    db: Db,
    with_trashed: bool,
    no_global_scope: bool,
    withs: Vec<Load>,
    /// Columns a relation query sets on `create` (`post.comments().create(..)`
    /// fills `post_id`).
    relation_keys: Vec<(String, serde_json::Value)>,
    /// The pivot table of a many-to-many relation query (`user.roles()`).
    pivot: Option<Pivot>,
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
            relation_keys: self.relation_keys.clone(),
            pivot: self.pivot.clone(),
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
                "{} has no searchable columns; add #[model(searchable = [\"col1\", \"col2\"])]",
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
        self.where_always(|q| q.where_not_null(&format!("{}.deleted_at", M::TABLE)))
    }

    /// Skip the model's [`ModelHooks::global_scope`].
    pub fn without_global_scope(mut self) -> Self {
        self.no_global_scope = true;
        self
    }

    /// Eager-load relations, including nested ones: `.with(&["posts", "posts.comments", "roles"])`.
    pub fn with(mut self, relations: &[&str]) -> Self {
        self.withs.extend(relations.iter().map(|r| Load::all(r)));
        self
    }

    /// Eager-load the rows of a relation that `f` chooses. A limit counts for
    /// each parent: `User::query().with_query("posts", |q| q.where_("published", true).latest().limit(3))`.
    pub fn with_query(mut self, relation: &str, f: impl FnOnce(QueryBuilder) -> QueryBuilder) -> Self {
        match Load::query::<M>(&self.db, relation, f) {
            Ok(load) => self.withs.push(load),
            Err(e) => self.qb = self.qb.with_error(e),
        }
        self
    }

    fn relation(&self, name: &str) -> Option<&'static RelationDef> {
        M::relations().iter().find(|r| r.name == name)
    }

    fn unknown_relation(&mut self, name: &str) {
        self.qb = self.qb.clone().with_error(relation::unknown(M::TABLE, M::relations(), name));
    }

    /// Add `{relation}_count` columns (declare a `posts_count: Option<i64>` field next to the `posts` relation).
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

    /// Add `{relation}_exists` columns (declare a `posts_exists: Option<bool>` field next to the `posts` relation).
    pub fn with_exists(mut self, relations: &[&str]) -> Self {
        for name in relations {
            match self.relation(name) {
                Some(def) => {
                    let sub = relation::related_subquery(&self.qb, M::TABLE, M::MORPH_NAME, def).select_raw("1", []);
                    self.qb = self.qb.select_exists(sub, &format!("{name}_exists"));
                }
                None => self.unknown_relation(name),
            }
        }
        self
    }

    fn push_aggregate(mut self, name: &str, function: &str, column: &str) -> Self {
        match self.relation(name) {
            Some(def) => {
                let sub = relation::related_subquery(&self.qb, M::TABLE, M::MORPH_NAME, def);
                let sub = sub.select_aggregate(function, column);
                self.qb = self.qb.select_sub(sub, &format!("{name}_{}_{column}", function.to_lowercase()));
            }
            None => self.unknown_relation(name),
        }
        self
    }

    /// Add the sum of a column of the related rows, 0 without rows:
    /// `.with_sum("orders", "total")` fills `orders_sum_total`.
    pub fn with_sum(self, relation: &str, column: &str) -> Self {
        self.push_aggregate(relation, "SUM", column)
    }

    /// Add the average of a column of the related rows: `.with_avg("reviews", "stars")` fills `reviews_avg_stars`.
    pub fn with_avg(self, relation: &str, column: &str) -> Self {
        self.push_aggregate(relation, "AVG", column)
    }

    /// Add the smallest value of a column of the related rows: `.with_min("orders", "total")` fills `orders_min_total`.
    pub fn with_min(self, relation: &str, column: &str) -> Self {
        self.push_aggregate(relation, "MIN", column)
    }

    /// Add the largest value of a column of the related rows: `.with_max("orders", "total")` fills `orders_max_total`.
    pub fn with_max(self, relation: &str, column: &str) -> Self {
        self.push_aggregate(relation, "MAX", column)
    }

    fn push_has(mut self, name: &str, not: bool, or: bool, f: impl FnOnce(QueryBuilder) -> QueryBuilder) -> Self {
        match self.relation(name) {
            Some(def) => {
                let mut sub = f(relation::related_subquery(&self.qb, M::TABLE, M::MORPH_NAME, def).select_raw("1", []));
                if matches!(def.kind, relation::RelationKind::BelongsToMany { .. }) {
                    sub = sub.qualified_columns((def.related_columns)());
                }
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

    /// Conditions no `or_where` can get around (see [`QueryBuilder::where_always`]).
    pub fn where_always(mut self, f: impl FnOnce(QueryBuilder) -> QueryBuilder) -> Self {
        self.qb = self.qb.where_always(f);
        self
    }

    /// The underlying untyped builder (with global and soft-delete scopes applied).
    pub fn builder(&self) -> QueryBuilder {
        let mut q = tenant::scope(self.qb.clone(), M::columns());
        if !self.no_global_scope {
            q = q.apply_scope(M::global_scope);
        }
        if M::SOFT_DELETES && !self.with_trashed {
            q = q.where_always(|q| q.where_null(&format!("{}.deleted_at", M::TABLE)));
        }
        // The pivot or joined table can have an `id` and timestamps of its own.
        if self.pivot.is_some() || q.has_joins() {
            q = q.own_columns().qualified_columns(M::columns());
        }
        q
    }

    async fn load(&self, q: QueryBuilder) -> Result<Vec<M>> {
        let mut rows = q.get_rows().await?;
        if rows.len() > 1 {
            chyabrung_core::debug::record_model(|| relation::describe::<M>());
        }
        relation::load(&self.db, M::TABLE, M::MORPH_NAME, M::relations(), &mut rows, &self.withs, false).await?;
        rows.into_iter().map(relation::model_of).collect()
    }

    /// Fetch all.
    pub async fn get(&self) -> Result<Vec<M>> {
        self.load(self.builder()).await
    }
    /// Insert a row from user data (respecting `FILLABLE`/`GUARDED`) on this
    /// query's database: `Post::on(&db).create(&input)`. On a relation query the
    /// relation's keys are filled in: `post.comments().create(&input)` sets `post_id`,
    /// and `user.roles().create(&input)` links the new role to the user.
    pub fn create<D: Serialize>(&self, data: &D) -> impl Future<Output = Result<M>> + Send {
        let query = self.clone();
        let value = serde_json::to_value(data);
        async move {
            let mut value = value?;
            mass_assign::<M>(&mut value);
            fill_relation_keys(&mut value, query.relation_keys.clone());
            insert_model(query, value).await
        }
    }
    /// Insert without mass-assignment protection (trusted data only).
    pub fn force_create<D: Serialize>(&self, data: &D) -> impl Future<Output = Result<M>> + Send {
        let query = self.clone();
        let value = serde_json::to_value(data);
        async move {
            let mut value = value?;
            fill_relation_keys(&mut value, query.relation_keys.clone());
            insert_model(query, value).await
        }
    }
    /// A column every row created through this query gets (used by relation queries).
    #[doc(hidden)]
    pub fn relation_key(mut self, column: &str, value: Value) -> Self {
        self.relation_keys.push((column.to_string(), value.to_json()));
        self
    }

    /// Mark this query as a many-to-many relation through `table` (used by relation queries).
    #[doc(hidden)]
    pub fn through_pivot(mut self, table: &str, parent_column: &str, related_column: &str, parent: Value) -> Self {
        self.pivot = Some(Pivot {
            table: table.to_string(),
            parent_column: parent_column.to_string(),
            related_column: related_column.to_string(),
            parent,
        });
        self
    }

    fn pivot(&self, what: &str) -> Result<&Pivot> {
        self.pivot.as_ref().ok_or_else(|| {
            Error::internal(format!(
                "`{what}` works on many-to-many relations, like `user.roles().{what}(..)`; this is a query on `{}`",
                M::TABLE
            ))
        })
    }

    fn in_db(&self, db: Db) -> Self {
        Self { db, ..self.clone() }
    }

    fn pivot_rows(&self, p: &Pivot) -> QueryBuilder {
        self.db.table(&p.table).where_(&p.parent_column, p.parent.clone())
    }

    /// Link a row to this many-to-many relation: `user.roles().attach(role.id).await?`
    /// adds a `role_user` row. Linking a row that is already linked does nothing.
    pub async fn attach(&self, id: impl Into<Value>) -> Result<()> {
        let p = self.pivot("attach")?;
        let id = id.into();
        if self.pivot_rows(p).where_(&p.related_column, id.clone()).exists().await? {
            return Ok(());
        }
        let row = p.row(&id);
        let pivot = self.db.table(&p.table);
        // Another request may link the same row right now: with a primary key
        // or unique index on the two columns, only one of them adds it.
        if self.db.dialect() != crate::Dialect::MySql {
            return pivot.insert_or_ignore(&[row]).await.map(|_| ());
        }
        // `INSERT IGNORE` of MySQL would also hide a role that does not exist.
        match pivot.insert(&row).await {
            Err(e) if !self.pivot_rows(p).where_(&p.related_column, id).exists().await? => Err(e),
            _ => Ok(()),
        }
    }

    /// Unlink a row from this many-to-many relation: `user.roles().detach(role.id).await?`.
    /// The related row itself stays.
    pub async fn detach(&self, id: impl Into<Value>) -> Result<()> {
        let p = self.pivot("detach")?;
        self.pivot_rows(p).where_(&p.related_column, id).delete().await.map(|_| ())
    }

    /// Unlink every row from this many-to-many relation.
    pub async fn detach_all(&self) -> Result<()> {
        let p = self.pivot("detach_all")?;
        self.pivot_rows(p).delete().await.map(|_| ())
    }

    /// Make exactly these rows linked: `user.roles().sync([1, 2]).await?` links
    /// roles 1 and 2 and unlinks every other role of this user. If one can't be
    /// linked, nothing changes.
    pub async fn sync<V: Into<Value>>(&self, ids: impl IntoIterator<Item = V>) -> Result<()> {
        let p = self.pivot("sync")?;
        let ids: Vec<Value> = ids.into_iter().map(Into::into).collect();
        self.db
            .transaction(|db| async move {
                let relation = self.in_db(db);
                relation.pivot_rows(p).where_not_in(&p.related_column, ids.clone()).delete().await?;
                let linked = relation.pivot_rows(p).pluck::<serde_json::Value>(&p.related_column).await?;
                let mut seen: HashSet<String> = linked.into_iter().map(|id| link_key(&Value::from_json(id))).collect();
                let ids: Vec<Value> = ids.into_iter().filter(|id| seen.insert(link_key(id))).collect();
                let rows: Vec<_> = ids.iter().map(|id| p.row(id)).collect();
                let pivot = relation.db.table(&p.table);
                if relation.db.dialect() != crate::Dialect::MySql {
                    return pivot.insert_or_ignore(&rows).await.map(|_| ());
                }
                match pivot.insert_many(&rows).await {
                    // Another request linked one of them just now.
                    Err(e) if e.status() == 409 => {
                        for id in ids {
                            relation.attach(id).await?;
                        }
                        Ok(())
                    }
                    done => done.map(|_| ()),
                }
            })
            .await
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
        let missing = Error::not_found(format!("{} {id} not found", singular(M::TABLE)));
        let is_text = matches!(id, Value::Text(_));
        let q = self.builder().where_always(|q| q.where_(&format!("{}.{}", M::TABLE, M::PRIMARY_KEY), id)).limit(1);
        match self.load(q).await {
            Err(e) if is_text && no_such_key(&e) => Err(missing),
            found => found?.into_iter().next().ok_or(missing),
        }
    }
    /// Find several by primary key.
    pub async fn find_many<V: Into<Value>>(&self, ids: impl IntoIterator<Item = V>) -> Result<Vec<M>> {
        self.load(self.builder().where_always(|q| q.where_in(&format!("{}.{}", M::TABLE, M::PRIMARY_KEY), ids))).await
    }
    /// Count.
    pub async fn count(&self) -> Result<i64> {
        self.builder().count().await
    }
    /// Whether any row matches.
    pub async fn exists(&self) -> Result<bool> {
        self.builder().exists().await
    }
    /// A slug for `text` that no row of this query has (see [`Model::unique_slug`]).
    /// Soft-deleted rows and rows hidden by the global scope count too: they still hold their slug.
    pub async fn unique_slug(&self, text: &str) -> Result<String> {
        let full = text.slug();
        let mut base: String = full.chars().take(MAX_SLUG).collect();
        base.truncate(base.trim_end_matches('-').len());
        if base.is_empty() {
            base = singular(M::TABLE).slug();
        }
        let rows = self.clone().with_trashed().without_global_scope();
        for n in 1..=50 {
            let slug = if n == 1 { base.clone() } else { format!("{base}-{n}") };
            if !rows.builder().where_always(|q| q.where_("slug", slug.as_str())).exists().await? {
                return Ok(slug);
            }
        }
        // A title used this often gets a random ending instead of more queries.
        Ok(format!("{base}-{:08x}", rand::random::<u32>()))
    }
    /// Paginate (relations from `with` are loaded for the page). Rows that are
    /// equal by your order come in the order of their primary key, so every
    /// row is on one page.
    pub async fn paginate(&self, page: u64, per_page: u64) -> Result<Page<M>> {
        let mut q = self.builder();
        if M::columns().contains(&M::PRIMARY_KEY) {
            q = q.then_by_key(M::TABLE, M::PRIMARY_KEY);
        }
        let (rows, mut page) = q.page(page, per_page).await?;
        if let Some(rows) = rows {
            page.data = self.load(rows).await?;
        }
        Ok(page)
    }
    /// Process all matching models in chunks, paging by primary key (stable and
    /// fast on big tables). A `limit` and `offset` count rows in that order.
    /// Stops at the first error. Returns the total processed.
    pub async fn chunk<F, Fut>(&self, size: u64, mut f: F) -> Result<u64>
    where
        F: FnMut(Vec<M>) -> Fut,
        Fut: Future<Output = Result<()>>,
    {
        let size = size.max(1);
        let pk = format!("{}.{}", M::TABLE, M::PRIMARY_KEY);
        let mut last: Option<Value> = None;
        let mut total = 0;
        let (most, skip) = self.builder().window();
        loop {
            let size = most.map_or(size, |most| size.min(most - total));
            if size == 0 {
                break;
            }
            let mut q = self.builder().reorder().order_by(&pk).with_window(size, if last.is_none() { skip } else { 0 });
            if let Some(l) = &last {
                q = q.where_always(|q| q.where_op(&pk, ">", l.clone()));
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
    /// Update matching rows, and their `updated_at`. Hooks are not run for bulk updates.
    pub async fn update(&self, data: &impl Serialize) -> Result<u64> {
        let mut data = serde_json::to_value(data)?;
        if let Some(obj) = data.as_object_mut().filter(|obj| M::TIMESTAMPS && !obj.is_empty()) {
            obj.entry("updated_at").or_insert_with(|| now().into());
        }
        self.builder().update(&data).await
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
