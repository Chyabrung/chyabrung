//! Sessions in the database: they can be ended on the server, so "log out"
//! and "log out other devices" also stop a stolen cookie.
//!
//! ```ignore
//! App::new().middleware(database_sessions(key))
//! ```
//!
//! The table needs a migration with one line:
//!
//! ```ignore
//! chyabrung::auth::session_table::tables!();
//! ```

use crate::crypto::Key;
use crate::session::{ended, unix_now, user_of, CookieStore, Data, SessionMiddleware, SessionStore, AUTH_KEY};
use chyabrung_core::{Error, Result};
use chyabrung_db::{Db, Schema};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

const TABLE: &str = "sessions";

/// How long an ended session is remembered, so that a request that began
/// before the logout does not bring it back.
const REMEMBER_ENDED: u64 = 60 * 60;

/// The longest cookie of a visitor who is not logged in. A larger session goes
/// to the table, because browsers drop cookies over 4 KB.
const VISITOR_COOKIE: usize = 3500;

/// Expired sessions are deleted at most this often, in seconds.
const SWEEP_EVERY: u64 = 10 * 60;

/// The migration of the table: `chyabrung::auth::session_table::tables!();`
pub use crate::__session_tables as tables;

#[doc(hidden)]
pub use chyabrung_db::Schema as TableSchema;

#[doc(hidden)]
#[macro_export]
macro_rules! __session_tables {
    () => {
        pub fn up(schema: &mut $crate::session_table::TableSchema) {
            $crate::session_table::create_tables(schema)
        }

        pub fn down(schema: &mut $crate::session_table::TableSchema) {
            $crate::session_table::drop_tables(schema)
        }
    };
}

/// Create the table (used by [`tables!`]).
pub fn create_tables(schema: &mut Schema) {
    schema.create(TABLE, |table| {
        table.string_len("id", 64).unique();
        table.string("user_id").nullable().index();
        table.text("data");
        table.boolean("ended").default(false);
        table.big_integer("expires_at").index();
    });
}

/// Drop the table (used by [`tables!`]).
pub fn drop_tables(schema: &mut Schema) {
    schema.drop_if_exists(TABLE);
}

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
    data: String,
}

fn hash(id: &str) -> String {
    Sha256::digest(id.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

fn explain(e: Error) -> Error {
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

    fn db(&self) -> Result<Db> {
        self.db.clone().map_or_else(Db::current, Ok)
    }

    async fn sweep(&self, db: &Db, now: u64) -> Result<()> {
        let last = self.swept.load(Ordering::Relaxed);
        if now.saturating_sub(last) < SWEEP_EVERY || self.swept.compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed).is_err() {
            return Ok(());
        }
        db.table(TABLE).where_op("expires_at", "<=", now as i64).delete().await?;
        Ok(())
    }

    async fn end(&self, column: &str, value: &str) -> Result<()> {
        let gone = serde_json::json!({ "ended": true, "user_id": null, "data": "", "expires_at": unix_now() + REMEMBER_ENDED });
        self.db()?.table(TABLE).where_(column, value).update(&gone).await.map_err(explain)?;
        Ok(())
    }
}

#[async_trait::async_trait]
impl SessionStore for DatabaseStore {
    async fn load(&self, cookie: &str) -> Option<(String, Data)> {
        let Some(id) = self.key.unsign(cookie) else {
            // Never a login: those are only in the table, where they can be ended.
            return self.visitors.load(cookie).await.filter(|(_, data)| !data.contains_key(AUTH_KEY));
        };
        let found = async {
            let db = self.db()?;
            db.table(TABLE).where_("id", hash(&id)).where_("ended", false).where_op("expires_at", ">", unix_now() as i64).first::<Row>().await
        };
        match found.await {
            Ok(row) => serde_json::from_str(&row?.data).ok().map(|data| (id, data)),
            Err(e) => {
                tracing::error!("failed to load a session: {}", explain(e).message());
                None
            }
        }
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
        let row = serde_json::json!({ "user_id": user_of(data), "data": serde_json::to_string(data)?, "expires_at": expires_at });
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
}
