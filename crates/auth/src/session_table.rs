//! Sessions in the database: they can be ended on the server, so "log out"
//! and "log out other devices" also stop a stolen cookie.
//!
//! ```ignore
//! App::new().middleware(database_sessions(key))
//! ```
//!
//! New apps have the migration of the table; `chy make:migration
//! create_sessions_table` makes it for an older app.

use crate::crypto::Key;
use crate::device::{hash, Device};
use crate::session::{ended, unix_now, user_of, CookieStore, Data, SessionMiddleware, SessionStore, AUTH_KEY};
use chyabrung_core::{Error, Result};
use chyabrung_db::{Db, QueryBuilder};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

pub(crate) const TABLE: &str = "sessions";

/// How long an ended session is remembered, so that a request that began
/// before the logout does not bring it back.
const REMEMBER_ENDED: u64 = 60 * 60;

/// The last use is written at most this often, in seconds.
const ACTIVE_EVERY: i64 = 60;

/// The longest cookie of a visitor who is not logged in. A larger session goes
/// to the table, because browsers drop cookies over 4 KB.
const VISITOR_COOKIE: usize = 3500;

/// Expired sessions are deleted at most this often, in seconds.
const SWEEP_EVERY: u64 = 10 * 60;

/// Like [`sessions`](crate::sessions), with the sessions in the database of
/// the app instead of in the cookie.
pub fn database_sessions(key: Key) -> SessionMiddleware {
    SessionMiddleware::new(DatabaseStore::new(key))
}

/// Keeps the sessions of logged-in users in the table `sessions`. The cookie
/// holds only a signed id, and the table only a hash of it: who reads the
/// table cannot log in with it.
///
/// While nobody is logged in, a small session stays in the signed cookie, so
/// bots and passing visitors do not fill the table.
#[derive(Clone, Debug)]
pub struct DatabaseStore {
    key: Key,
    visitors: CookieStore,
    db: Option<Db>,
    swept: Arc<AtomicU64>,
}

#[derive(serde::Deserialize)]
struct Row {
    id: String,
    data: String,
    last_active_at: i64,
}

pub(crate) fn explain(e: Error) -> Error {
    let m = e.message();
    if m.contains(TABLE) && ["no such table", "does not exist", "doesn't exist"].iter().any(|s| m.contains(s)) {
        return Error::internal(
            "The table `sessions` doesn't exist yet. Make it with `chy make:migration create_sessions_table`, then run `chy db:migrate`",
        );
    }
    e
}

impl DatabaseStore {
    /// Sessions in the database of the app.
    pub fn new(key: Key) -> Self {
        Self { visitors: CookieStore::new(key.derive("visitor")), key: key.derive("session-id"), db: None, swept: Arc::default() }
    }

    /// Sessions in another database.
    pub fn on(mut self, db: &Db) -> Self {
        self.db = Some(db.clone());
        self
    }

    pub(crate) fn db(&self) -> Result<Db> {
        self.db.clone().map_or_else(Db::current, Ok)
    }

    /// The sessions that have not ended.
    pub(crate) fn live(&self) -> Result<QueryBuilder> {
        Ok(self.db()?.table(TABLE).where_("ended", false).where_op("expires_at", ">", unix_now() as i64))
    }

    /// Note that a session is in use.
    async fn active(&self, row: &Row) {
        let now = unix_now() as i64;
        if now - row.last_active_at < ACTIVE_EVERY {
            return;
        }
        let write = async { self.live()?.where_("id", &row.id).update(&serde_json::json!({ "last_active_at": now })).await };
        if let Err(e) = write.await {
            tracing::warn!("could not save the last use of a session: {}", e.message());
        }
    }

    pub(crate) async fn sweep(&self, db: &Db, now: u64) -> Result<()> {
        let last = self.swept.load(Ordering::Relaxed);
        if now.saturating_sub(last) < SWEEP_EVERY || self.swept.compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed).is_err() {
            return Ok(());
        }
        db.table(TABLE).where_op("expires_at", "<=", now as i64).delete().await?;
        Ok(())
    }

    pub(crate) async fn end(&self, column: &str, value: &str) -> Result<()> {
        let gone = serde_json::json!({ "ended": true, "user_id": null, "data": "", "refresh_hash": null, "expires_at": unix_now() + REMEMBER_ENDED });
        self.db()?.table(TABLE).where_(column, value).update(&gone).await.map_err(explain)?;
        Ok(())
    }
}

#[async_trait::async_trait]
impl SessionStore for DatabaseStore {
    async fn load(&self, cookie: &str) -> Result<Option<(String, Data)>> {
        let Some(id) = self.key.unsign(cookie) else {
            // Never a login: those are only in the table, where they can be ended.
            return Ok(self.visitors.load(cookie).await?.filter(|(_, data)| !data.contains_key(AUTH_KEY)));
        };
        let Some(row) = self.live()?.where_("id", hash(&id)).first::<Row>().await.map_err(explain)? else { return Ok(None) };
        self.active(&row).await;
        Ok(serde_json::from_str(&row.data).ok().map(|data| (id, data)))
    }

    async fn save(&self, id: &str, data: &Data, ttl: Duration) -> Result<String> {
        if !data.contains_key(AUTH_KEY) {
            let cookie = self.visitors.save(id, data, ttl).await?;
            if cookie.len() <= VISITOR_COOKIE {
                return Ok(cookie);
            }
        }
        let db = self.db()?;
        let now = unix_now();
        self.sweep(&db, now).await.map_err(explain)?;
        let key = hash(id);
        let expires_at = i64::try_from(now.saturating_add(ttl.as_secs())).unwrap_or(i64::MAX);
        let row = serde_json::json!({ "user_id": user_of(data), "data": serde_json::to_string(data)?, "last_active_at": now, "expires_at": expires_at });
        let update = || async { db.table(TABLE).where_("id", key.clone()).where_("ended", false).update(&row).await };
        if update().await.map_err(explain)? == 0 {
            let mut new = row.clone();
            new["id"] = key.clone().into();
            new["ended"] = false.into();
            // Another request may have added it in the meantime; or it has ended.
            if db.table(TABLE).insert_or_ignore(&[new]).await.map_err(explain)? == 0 && update().await? == 0 {
                return Err(ended());
            }
        }
        Ok(self.key.sign(id))
    }

    async fn destroy(&self, id: &str) -> Result<()> {
        self.end("id", &hash(id)).await
    }

    fn page_key(&self) -> Option<Key> {
        Some(self.key.derive("page"))
    }

    async fn destroy_user(&self, user_id: &str) -> Result<()> {
        self.end("user_id", user_id).await
    }

    async fn devices(&self, user_id: &str) -> Result<Vec<Device>> {
        let rows: Vec<Row> = self.live()?.where_("user_id", user_id).get().await.map_err(explain)?;
        let device = |row: Row| Device::with_id(row.id, &serde_json::from_str(&row.data).unwrap_or_default(), row.last_active_at);
        Ok(rows.into_iter().map(device).collect())
    }

    async fn destroy_device(&self, user_id: &str, device_id: &str) -> Result<bool> {
        if self.live()?.where_("user_id", user_id).where_("id", device_id).count().await.map_err(explain)? == 0 {
            return Ok(false);
        }
        self.end("id", device_id).await?;
        Ok(true)
    }

    fn database(&self) -> Option<&DatabaseStore> {
        Some(self)
    }
}
