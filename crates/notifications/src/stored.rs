//! Notifications in the database.

use crate::Notifiable;
use chyabrung_core::time::Timestamp;
use chyabrung_core::{Error, Result};
use chyabrung_db::{Db, Page, QueryBuilder};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const TABLE: &str = "notifications";

/// How many [`Notifications::get`] returns when you don't say.
const NEWEST: u64 = 50;

/// A notification in a user's list.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StoredNotification {
    /// The id, for [`Notifications::mark_read`].
    pub id: i64,
    /// What kind it is, like `order_shipped`.
    pub kind: String,
    /// What `Notification::data` returned.
    pub data: Value,
    /// When the user read it.
    pub read_at: Option<Timestamp>,
    /// When it was sent.
    pub created_at: Timestamp,
}

#[derive(Deserialize)]
struct Row {
    id: i64,
    kind: String,
    data: String,
    read_at: Option<Timestamp>,
    created_at: Timestamp,
}

impl From<Row> for StoredNotification {
    fn from(row: Row) -> Self {
        let data = serde_json::from_str(&row.data).unwrap_or(Value::Null);
        Self { id: row.id, kind: row.kind, data, read_at: row.read_at, created_at: row.created_at }
    }
}

pub(crate) fn row<U: Notifiable>(user: &U, kind: &str, data: &Value) -> Result<Value> {
    Ok(json!({
        "user_type": U::MORPH_NAME,
        "user_id": user.primary_key_value().to_string(),
        "kind": kind,
        "data": serde_json::to_string(data)?,
        "created_at": chyabrung_core::now().timestamp(),
    }))
}

pub(crate) async fn insert(row: &Value) -> Result<()> {
    Db::current()?.table(TABLE).insert(row).await.map_err(explain)?;
    Ok(())
}

fn explain(e: Error) -> Error {
    let m = e.message();
    if m.contains(TABLE) && ["no such table", "does not exist", "doesn't exist"].iter().any(|s| m.contains(s)) {
        return Error::internal(
            "The table `notifications` doesn't exist yet. Make it with `chy make:migration create_notifications_table`, then run `chy db:migrate`",
        );
    }
    e
}

/// The notifications kept for one user: `user.notifications()`. Everything
/// here only ever touches the notifications of that user.
#[derive(Debug, Clone)]
#[must_use = "add `.get().await?`"]
pub struct Notifications {
    user_type: &'static str,
    user_id: String,
    unread: bool,
    take: u64,
}

impl Notifications {
    pub(crate) fn of<U: Notifiable>(user: &U) -> Self {
        Self { user_type: U::MORPH_NAME, user_id: user.primary_key_value().to_string(), unread: false, take: NEWEST }
    }

    fn query(&self) -> Result<QueryBuilder> {
        let all = Db::current()?.table(TABLE).where_("user_type", self.user_type).where_("user_id", &self.user_id);
        Ok(if self.unread { all.where_null("read_at") } else { all })
    }

    /// Only the ones the user has not read.
    pub fn unread(mut self) -> Self {
        self.unread = true;
        self
    }

    /// At most this many (default 50).
    pub fn take(mut self, n: u64) -> Self {
        self.take = n;
        self
    }

    /// The newest ones.
    pub async fn get(&self) -> Result<Vec<StoredNotification>> {
        let rows: Vec<Row> = self.query()?.order_by_desc("id").take(self.take).get().await.map_err(explain)?;
        Ok(rows.into_iter().map(Into::into).collect())
    }

    /// One page of them, newest first. Pages start at 1.
    pub async fn paginate(&self, page: u64, per_page: u64) -> Result<Page<StoredNotification>> {
        let rows: Page<Row> = self.query()?.order_by_desc("id").paginate(page, per_page).await.map_err(explain)?;
        Ok(Page {
            data: rows.data.into_iter().map(Into::into).collect(),
            total: rows.total,
            per_page: rows.per_page,
            current_page: rows.current_page,
            last_page: rows.last_page,
        })
    }

    /// How many there are: `user.notifications().unread().count().await?`.
    pub async fn count(&self) -> Result<i64> {
        self.query()?.count().await.map_err(explain)
    }

    async fn one(&self, id: i64) -> Result<QueryBuilder> {
        let one = self.query()?.where_("id", id);
        match one.count().await.map_err(explain)? {
            0 => Err(Error::not_found("This notification does not exist")),
            _ => Ok(one),
        }
    }

    /// Mark one as read. A `404` when this user has no such notification.
    pub async fn mark_read(&self, id: i64) -> Result<()> {
        let now = chyabrung_core::now().timestamp();
        self.one(id).await?.where_null("read_at").update(&json!({ "read_at": now })).await?;
        Ok(())
    }

    /// Mark all of them as read. Returns how many were unread.
    pub async fn mark_all_read(&self) -> Result<u64> {
        let now = chyabrung_core::now().timestamp();
        self.query()?.where_null("read_at").update(&json!({ "read_at": now })).await.map_err(explain)
    }

    /// Delete one. A `404` when this user has no such notification.
    pub async fn delete(&self, id: i64) -> Result<()> {
        self.one(id).await?.delete().await?;
        Ok(())
    }

    /// Delete all of them, for example with the account. Returns how many.
    pub async fn delete_all(&self) -> Result<u64> {
        self.query()?.delete().await.map_err(explain)
    }
}
