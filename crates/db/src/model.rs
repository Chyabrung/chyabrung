//! The [`Model`] trait: Eloquent-style models with relationships.
//!
//! ```ignore
//! #[derive(Model, Serialize, Deserialize, Clone)]
//! #[model(table = "users", timestamps)]
//! struct User { id: i64, name: String, created_at: Option<String>, updated_at: Option<String> }
//!
//! #[derive(Model, Serialize, Deserialize, Clone)]
//! struct Post { id: i64, user_id: i64, title: String }
//!
//! let user = User::create(&db, &json!({"name": "Ann"})).await?;
//! let posts: Vec<Post> = user.has_many::<Post>(&db, "user_id").get().await?;
//! let author: Option<User> = posts[0].belongs_to::<User>(&db, posts[0].user_id).await?;
//! ```

use crate::db::Db;
use crate::query::{Page, QueryBuilder};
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

/// A database-backed model. Usually derived with `#[derive(Model)]`.
pub trait Model: Serialize + DeserializeOwned + Send + Sync + Sized + 'static {
    /// Table name.
    const TABLE: &'static str;
    /// Primary key column.
    const PRIMARY_KEY: &'static str;
    /// Maintain `created_at` / `updated_at`.
    const TIMESTAMPS: bool = false;
    /// Use `deleted_at` soft deletes.
    const SOFT_DELETES: bool = false;

    /// Persisted column names.
    fn columns() -> &'static [&'static str];
    /// This instance's primary key value.
    fn primary_key_value(&self) -> Value;

    /// Start a typed query.
    fn query(db: &Db) -> ModelQuery<Self> {
        ModelQuery { qb: db.table(Self::TABLE), with_trashed: false, _m: PhantomData }
    }

    /// Find by primary key (404 if missing).
    fn find(db: &Db, id: impl Into<Value>) -> impl Future<Output = Result<Self>> + Send {
        let q = Self::query(db);
        let id = id.into();
        async move { q.find(id).await }
    }

    /// All rows.
    fn all(db: &Db) -> impl Future<Output = Result<Vec<Self>>> + Send {
        let q = Self::query(db);
        async move { q.get().await }
    }

    /// Insert a new row from any serializable data and return the created model.
    fn create<D: Serialize>(db: &Db, data: &D) -> impl Future<Output = Result<Self>> + Send {
        let db = db.clone();
        let value = serde_json::to_value(data);
        async move {
            let mut value = value?;
            if let Some(obj) = value.as_object_mut() {
                if Self::TIMESTAMPS {
                    let n = now();
                    obj.entry("created_at").or_insert_with(|| n.clone().into());
                    obj.entry("updated_at").or_insert_with(|| n.into());
                }
                obj.retain(|k, _| Self::columns().is_empty() || Self::columns().contains(&k.as_str()));
                if matches!(obj.get(Self::PRIMARY_KEY), Some(serde_json::Value::Number(n)) if n.as_i64() == Some(0)) {
                    obj.remove(Self::PRIMARY_KEY);
                }
            }
            let has_pk = value.get(Self::PRIMARY_KEY).map(|v| !v.is_null()).unwrap_or(false);
            let qb = db.table(Self::TABLE);
            let id: Value = if has_pk {
                qb.insert(&value).await?;
                Value::from_json(value.get(Self::PRIMARY_KEY).cloned().unwrap_or_default())
            } else {
                Value::Int(qb.insert_get_key(&value, Self::PRIMARY_KEY).await?)
            };
            Self::query(&db).with_trashed().find(id).await
        }
    }

    /// Persist changes to all columns of this instance (by primary key).
    fn save(&self, db: &Db) -> impl Future<Output = Result<()>> + Send {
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
            let n = db.table(Self::TABLE).where_(Self::PRIMARY_KEY, pk).update(&value).await?;
            if n == 0 {
                return Err(Error::not_found(format!("{} record no longer exists", Self::TABLE)));
            }
            Ok(())
        }
    }

    /// Delete this row (soft delete when enabled).
    fn delete(&self, db: &Db) -> impl Future<Output = Result<()>> + Send {
        let q = db.table(Self::TABLE).where_(Self::PRIMARY_KEY, self.primary_key_value());
        async move {
            if Self::SOFT_DELETES {
                q.update(&serde_json::json!({ "deleted_at": now() })).await?;
            } else {
                q.delete().await?;
            }
            Ok(())
        }
    }

    /// Permanently delete this row, even with soft deletes.
    fn force_delete(&self, db: &Db) -> impl Future<Output = Result<()>> + Send {
        let q = db.table(Self::TABLE).where_(Self::PRIMARY_KEY, self.primary_key_value());
        async move { q.delete().await.map(|_| ()) }
    }

    /// Re-fetch this model from the database.
    fn refresh(&self, db: &Db) -> impl Future<Output = Result<Self>> + Send {
        let q = Self::query(db).with_trashed();
        let id = self.primary_key_value();
        async move { q.find(id).await }
    }

    /// One-to-many: rows of `R` whose `foreign_key` equals this model's key.
    fn has_many<R: Model>(&self, db: &Db, foreign_key: &str) -> ModelQuery<R> {
        R::query(db).where_(foreign_key, self.primary_key_value())
    }

    /// One-to-one: the first `R` whose `foreign_key` equals this model's key.
    fn has_one<R: Model>(&self, db: &Db, foreign_key: &str) -> impl Future<Output = Result<Option<R>>> + Send {
        let q = R::query(db).where_(foreign_key, self.primary_key_value());
        async move { q.first().await }
    }

    /// Inverse relation: the `R` referenced by a foreign key value of this model.
    fn belongs_to<R: Model>(&self, db: &Db, foreign_key_value: impl Into<Value>) -> impl Future<Output = Result<Option<R>>> + Send {
        let q = R::query(db).where_(R::PRIMARY_KEY, foreign_key_value);
        async move { q.first().await }
    }

    /// Many-to-many through a pivot table.
    ///
    /// `user.belongs_to_many::<Role>(&db, "role_user", "user_id", "role_id")`
    fn belongs_to_many<R: Model>(&self, db: &Db, pivot: &str, foreign_key: &str, related_key: &str) -> ModelQuery<R> {
        let related = format!("{}.{}", R::TABLE, R::PRIMARY_KEY);
        let mut q = R::query(db);
        q.qb = q
            .qb
            .select(&[&format!("{}.*", R::TABLE)])
            .join(pivot, &format!("{pivot}.{related_key}"), "=", &related)
            .where_(&format!("{pivot}.{foreign_key}"), self.primary_key_value());
        q
    }

    /// Eager-load a has-many relation for many parents in one query.
    /// Returns children grouped by the parent's primary key (as a string).
    fn load_many<R: Model>(
        db: &Db,
        parents: &[Self],
        foreign_key: &str,
    ) -> impl Future<Output = Result<HashMap<String, Vec<R>>>> + Send {
        let keys: Vec<Value> = parents.iter().map(Model::primary_key_value).collect();
        let q = R::query(db).where_in(foreign_key, keys);
        let fk = foreign_key.to_string();
        async move {
            let rows = q.builder().get_rows().await?;
            let mut out: HashMap<String, Vec<R>> = HashMap::new();
            for row in rows {
                let key = row.iter().find(|(k, _)| *k == fk).map(|(_, v)| v.key()).unwrap_or_default();
                let item: R = crate::de::from_row(row)
                    .map_err(|e| Error::internal(format!("Failed to map `{}` row: {e}", R::TABLE)))?;
                out.entry(key).or_default().push(item);
            }
            Ok(out)
        }
    }
}

/// A typed query for a [`Model`].
pub struct ModelQuery<M> {
    pub(crate) qb: QueryBuilder,
    with_trashed: bool,
    _m: PhantomData<fn() -> M>,
}

impl<M> Clone for ModelQuery<M> {
    fn clone(&self) -> Self {
        Self { qb: self.qb.clone(), with_trashed: self.with_trashed, _m: PhantomData }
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
        /// See [`QueryBuilder::where_null`].
        fn where_null(column: &str);
        /// See [`QueryBuilder::where_not_null`].
        fn where_not_null(column: &str);
        /// See [`QueryBuilder::where_like`].
        fn where_like(column: &str, pattern: impl Into<String>);
        /// See [`QueryBuilder::order_by`].
        fn order_by(column: &str);
        /// See [`QueryBuilder::order_by_desc`].
        fn order_by_desc(column: &str);
        /// See [`QueryBuilder::latest`].
        fn latest();
        /// See [`QueryBuilder::limit`].
        fn limit(n: u64);
        /// See [`QueryBuilder::offset`].
        fn offset(n: u64);
        /// See [`QueryBuilder::join`].
        fn join(table: &str, a: &str, op: &str, b: &str);
        /// See [`QueryBuilder::left_join`].
        fn left_join(table: &str, a: &str, op: &str, b: &str);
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

    /// Include soft-deleted rows.
    pub fn with_trashed(mut self) -> Self {
        self.with_trashed = true;
        self
    }

    /// Only soft-deleted rows.
    pub fn only_trashed(mut self) -> Self {
        self.with_trashed = true;
        self.qb = self.qb.where_not_null("deleted_at");
        self
    }

    /// The underlying untyped builder (with soft-delete scope applied).
    pub fn builder(&self) -> QueryBuilder {
        if M::SOFT_DELETES && !self.with_trashed {
            self.qb.clone().where_null(&format!("{}.deleted_at", M::TABLE))
        } else {
            self.qb.clone()
        }
    }

    /// Fetch all.
    pub async fn get(&self) -> Result<Vec<M>> {
        self.builder().get().await
    }
    /// Fetch the first.
    pub async fn first(&self) -> Result<Option<M>> {
        self.builder().first().await
    }
    /// Fetch the first or 404.
    pub async fn first_or_fail(&self) -> Result<M> {
        self.builder().first_or_fail().await
    }
    /// Find by primary key or 404.
    pub async fn find(&self, id: impl Into<Value>) -> Result<M> {
        let id = id.into();
        let shown = id.to_string();
        self.builder()
            .where_(&format!("{}.{}", M::TABLE, M::PRIMARY_KEY), id)
            .first()
            .await?
            .ok_or_else(|| Error::not_found(format!("{} {shown} not found", singular(M::TABLE))))
    }
    /// Count.
    pub async fn count(&self) -> Result<i64> {
        self.builder().count().await
    }
    /// Whether any row matches.
    pub async fn exists(&self) -> Result<bool> {
        self.builder().exists().await
    }
    /// Paginate.
    pub async fn paginate(&self, page: u64, per_page: u64) -> Result<Page<M>> {
        self.builder().paginate(page, per_page).await
    }
    /// Update matching rows.
    pub async fn update(&self, data: &impl Serialize) -> Result<u64> {
        self.builder().update(data).await
    }
    /// Delete matching rows (soft when enabled).
    pub async fn delete(&self) -> Result<u64> {
        if M::SOFT_DELETES {
            self.builder().update(&serde_json::json!({ "deleted_at": now() })).await
        } else {
            self.builder().delete().await
        }
    }
}

fn singular(table: &str) -> String {
    let t = table.strip_suffix("ies").map(|s| format!("{s}y")).or_else(|| table.strip_suffix('s').map(str::to_owned));
    let t = t.unwrap_or_else(|| table.to_string());
    let mut c = t.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => t,
    }
}
