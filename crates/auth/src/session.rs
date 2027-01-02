//! Cookie-based sessions.
//!
//! Two stores ship with Chyabrung:
//! - [`CookieStore`] (default): all data lives in a signed cookie. Stateless and
//!   multi-instance friendly; keep data small (< 4 KB). Data is signed, not encrypted.
//!   Because nothing is stored on the server, logging out cannot revoke a copy
//!   of the cookie someone else already has: it stays valid until it expires.
//!   Use a server-side store (or a short `ttl`) when you need revocation.
//! - [`MemoryStore`]: data stays on the server; the cookie holds a signed id.
//!
//! Implement [`SessionStore`] for Redis or database storage.
//!
//! ```
//! # use chyabrung_core::prelude::*;
//! # use chyabrung_auth::{sessions, Session, Key};
//! async fn visit(session: Session) -> String {
//!     let n: u32 = session.get("visits").unwrap_or(0) + 1;
//!     let _ = session.insert("visits", &n);
//!     format!("visit #{n}")
//! }
//! let app = App::bare().middleware(sessions(Key::generate())).routes(|route| {
//!     route.get("/", visit);
//! });
//! ```

use crate::crypto::{random_token, Key};
use crate::device::{self, Device, DEVICE_KEY};
use crate::identity::{Identity, Roles};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use chyabrung_core::clock;
use chyabrung_core::extract::app_context;
use chyabrung_core::form::SubmittedForm;
use chyabrung_core::live::Sealer;
use chyabrung_core::middleware::{Middleware, Next};
use chyabrung_core::{
    Cookie, Cookies, Error, ErrorReport, FormState, FromRequestParts, IntoResponse, IntoResponseParts, Redirect, Request, RequestExt,
    Response, Result, SameSite,
};
use futures_util::future::BoxFuture;
use http::request::Parts;
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub(crate) type Data = serde_json::Map<String, serde_json::Value>;

/// A session storage backend.
#[async_trait::async_trait]
pub trait SessionStore: Send + Sync {
    /// Load `(session_id, data)` from the cookie value. `None` when there is
    /// no such session; an error when the store cannot tell, for example
    /// because its database is away. The visitor then gets the error and
    /// keeps the cookie, instead of being logged out.
    async fn load(&self, cookie: &str) -> Result<Option<(String, Data)>>;
    /// Persist and return the new cookie value. A server-side store should
    /// refuse an id that was [destroyed](Self::destroy), so a slow request
    /// can't bring back a session the visitor logged out of.
    async fn save(&self, id: &str, data: &Data, ttl: Duration) -> Result<String>;
    /// Delete a session.
    async fn destroy(&self, id: &str) -> Result<()>;
    /// The key for what pages carry to the browser and back, such as the
    /// state of live pages. Without one, live pages do not work.
    fn page_key(&self) -> Option<Key> {
        None
    }
    /// End every session of a user. Only stores that keep the sessions on
    /// the server can do it.
    async fn destroy_user(&self, _user_id: &str) -> Result<()> {
        Err(only_on_the_server())
    }
    /// The sessions of a user that have not ended: see [`Device::of_session`].
    /// Only stores that keep the sessions on the server can do it.
    async fn devices(&self, _user_id: &str) -> Result<Vec<Device>> {
        Err(only_on_the_server())
    }
    /// End the session of this user with this [`Device::id`]. `false` when the
    /// user has no such session.
    async fn destroy_device(&self, _user_id: &str, _device_id: &str) -> Result<bool> {
        Err(only_on_the_server())
    }
    /// The store in the database, which also keeps refresh tokens.
    #[cfg(feature = "db")]
    #[doc(hidden)]
    fn database(&self) -> Option<&crate::DatabaseStore> {
        None
    }
}

fn only_on_the_server() -> Error {
    Error::internal(
        "Sessions in cookies cannot be listed or ended from the server. Keep them in the database: `database_sessions(key)` instead of `sessions(key)`",
    )
}

/// Stores session data in a signed cookie.
#[derive(Debug, Clone)]
pub struct CookieStore {
    key: Key,
}

impl CookieStore {
    /// Create with a signing key (a purpose-specific subkey is derived from it).
    pub fn new(key: Key) -> Self {
        Self { key: key.derive("session-cookie") }
    }
}

pub(crate) fn unix_now() -> u64 {
    clock::now_ms().unsigned_abs() / 1000
}

#[async_trait::async_trait]
impl SessionStore for CookieStore {
    async fn load(&self, cookie: &str) -> Result<Option<(String, Data)>> {
        Ok(self.read(cookie))
    }
    async fn save(&self, id: &str, data: &Data, ttl: Duration) -> Result<String> {
        let v = serde_json::json!({ "id": id, "exp": unix_now() + ttl.as_secs(), "data": data });
        let encoded = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&v)?);
        let signed = self.key.sign(&encoded);
        if signed.len() > 4000 {
            tracing::warn!("session cookie is {} bytes; browsers may drop cookies over 4KB", signed.len());
        }
        Ok(signed)
    }
    async fn destroy(&self, _id: &str) -> Result<()> {
        Ok(())
    }
    fn page_key(&self) -> Option<Key> {
        Some(self.key.derive("page"))
    }
}

impl CookieStore {
    fn read(&self, cookie: &str) -> Option<(String, Data)> {
        let payload = self.key.unsign(cookie)?;
        let bytes = URL_SAFE_NO_PAD.decode(payload).ok()?;
        let v: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
        let exp = v.get("exp")?.as_u64()?;
        if exp < unix_now() {
            return None;
        }
        let id = v.get("id")?.as_str()?.to_string();
        let data = v.get("data")?.as_object()?.clone();
        Some((id, data))
    }
}

/// How long [`MemoryStore`] remembers that a session ended, for requests that
/// started before it did.
const REMEMBER_ENDED: Duration = Duration::from_secs(60 * 60);

/// The error code of a save after the session ended.
const ENDED: &str = "session_ended";

/// How often [`MemoryStore`] drops expired sessions.
const SWEEP_EVERY: Duration = Duration::from_secs(60);

/// Default upper bound on sessions kept by [`MemoryStore`].
const DEFAULT_MAX_SESSIONS: usize = 100_000;

/// Where the logged-in identity lives in the session.
pub(crate) const AUTH_KEY: &str = "_auth";

/// Whether the visitor asked to stay logged in.
const REMEMBER_KEY: &str = "_remember";

/// The id of the user who is logged in to a session.
pub(crate) fn user_of(data: &Data) -> Option<&str> {
    data.get(AUTH_KEY)?.get("id")?.as_str()
}

/// What saving a session answers when it was ended in the meantime.
pub(crate) fn ended() -> Error {
    Error::unauthorized("This session has ended").with_code(ENDED)
}

/// A session in a [`MemoryStore`].
struct Kept {
    data: Data,
    expires: Instant,
    active: u64,
}

/// Server-side in-memory session store. Logging out deletes the session, so
/// copies of the cookie stop working immediately. Single process only.
///
/// At most [`max_sessions`](MemoryStore::max_sessions) sessions are kept
/// (100 000 by default). When it is full, sessions of visitors who are not
/// logged in are dropped first, so a flood of cookieless requests cannot
/// exhaust memory or log real users out.
#[derive(Clone)]
pub struct MemoryStore {
    key: Key,
    map: Arc<Mutex<HashMap<String, Kept>>>,
    /// Sessions that were destroyed, and when.
    ended: Arc<Mutex<HashMap<String, Instant>>>,
    last_sweep: Arc<Mutex<Instant>>,
    max: usize,
}

impl std::fmt::Debug for MemoryStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemoryStore").finish_non_exhaustive()
    }
}

impl MemoryStore {
    /// Create with a key for signing session ids (a purpose-specific subkey is derived from it).
    pub fn new(key: Key) -> Self {
        Self {
            key: key.derive("session-id"),
            map: Arc::new(Mutex::new(HashMap::new())),
            ended: Arc::default(),
            last_sweep: Arc::new(Mutex::new(clock::instant())),
            max: DEFAULT_MAX_SESSIONS,
        }
    }
    /// The most sessions to keep (default 100 000).
    pub fn max_sessions(mut self, max: usize) -> Self {
        self.max = max.max(1);
        self
    }
    /// How many sessions are stored now.
    pub fn len(&self) -> usize {
        self.lock().len()
    }
    /// Whether no sessions are stored.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Kept>> {
        match self.map.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        }
    }
}

/// Make room in a full store: drop expired sessions, then anonymous ones
/// (oldest expiry first), and only then logged-in ones, down to 90% of `max`.
fn make_room(m: &mut HashMap<String, Kept>, max: usize, now: Instant) {
    m.retain(|_, s| s.expires > now);
    if m.len() < max {
        return;
    }
    let target = max - max / 10 - 1;
    for anonymous_only in [true, false] {
        if m.len() <= target {
            return;
        }
        let mut victims: Vec<(Instant, String)> = m
            .iter()
            .filter(|(_, s)| !anonymous_only || !s.data.contains_key(AUTH_KEY))
            .map(|(k, s)| (s.expires, k.clone()))
            .collect();
        victims.sort_unstable();
        let excess = m.len() - target;
        for (_, k) in victims.into_iter().take(excess) {
            m.remove(&k);
        }
    }
}

/// Remember that a session ended. Of more than `max`, the oldest are forgotten.
fn remember_ended(ended: &mut HashMap<String, Instant>, id: String, max: usize) {
    if ended.len() >= max && !ended.contains_key(&id) {
        let mut times: Vec<Instant> = ended.values().copied().collect();
        times.sort_unstable();
        // A tenth at once, so that this does not run for every logout.
        let newest = times[times.len() / 10];
        ended.retain(|_, at| *at > newest);
    }
    ended.insert(id, clock::instant());
}

#[async_trait::async_trait]
impl SessionStore for MemoryStore {
    async fn load(&self, cookie: &str) -> Result<Option<(String, Data)>> {
        let Some(id) = self.key.unsign(cookie) else { return Ok(None) };
        let mut m = self.lock();
        Ok(match m.get_mut(&id) {
            Some(s) if s.expires < clock::instant() => {
                m.remove(&id);
                None
            }
            Some(s) => {
                s.active = unix_now();
                let data = s.data.clone();
                Some((id, data))
            }
            None => None,
        })
    }
    async fn save(&self, id: &str, data: &Data, ttl: Duration) -> Result<String> {
        let now = clock::instant();
        // Drop expired sessions at most once a minute, not on every request.
        let sweep = {
            let mut last = self.last_sweep.lock().unwrap_or_else(|p| p.into_inner());
            let due = now.duration_since(*last) >= SWEEP_EVERY;
            if due {
                *last = now;
            }
            due
        };
        let mut m = self.lock();
        let mut gone = self.ended.lock().unwrap_or_else(|p| p.into_inner());
        if sweep {
            m.retain(|_, s| s.expires > now);
            gone.retain(|_, at| now.saturating_duration_since(*at) < REMEMBER_ENDED);
        }
        // A request that began before the logout must not bring it back.
        if gone.contains_key(id) {
            return Err(ended());
        }
        drop(gone);
        if m.len() >= self.max && !m.contains_key(id) {
            make_room(&mut m, self.max, now);
        }
        m.insert(id.to_string(), Kept { data: data.clone(), expires: now + ttl, active: unix_now() });
        Ok(self.key.sign(id))
    }
    async fn destroy(&self, id: &str) -> Result<()> {
        let mut m = self.lock();
        m.remove(id);
        remember_ended(&mut self.ended.lock().unwrap_or_else(|p| p.into_inner()), id.to_string(), self.max);
        Ok(())
    }
    fn page_key(&self) -> Option<Key> {
        Some(self.key.derive("page"))
    }
    async fn destroy_user(&self, user_id: &str) -> Result<()> {
        let mut m = self.lock();
        let mut ended = self.ended.lock().unwrap_or_else(|p| p.into_inner());
        m.retain(|id, s| {
            let other = user_of(&s.data) != Some(user_id);
            if !other {
                remember_ended(&mut ended, id.clone(), self.max);
            }
            other
        });
        Ok(())
    }
    async fn devices(&self, user_id: &str) -> Result<Vec<Device>> {
        let (m, now) = (self.lock(), clock::instant());
        let theirs = m.iter().filter(|(_, s)| s.expires > now && user_of(&s.data) == Some(user_id));
        Ok(theirs.map(|(id, s)| Device::of_session(id, &s.data, i64::try_from(s.active).unwrap_or(i64::MAX))).collect())
    }
    async fn destroy_device(&self, user_id: &str, device_id: &str) -> Result<bool> {
        let found = self.lock().iter().find(|(id, s)| user_of(&s.data) == Some(user_id) && device::hash(id) == device_id).map(|(id, _)| id.clone());
        match found {
            Some(id) => self.destroy(&id).await.map(|()| true),
            None => Ok(false),
        }
    }
}

#[derive(Debug, Default)]
struct Inner {
    id: String,
    previous_id: Option<String>,
    data: Data,
    flashed: Data,
    modified: bool,
    destroyed: bool,
    is_new: bool,
    /// The device of this request, kept when somebody logs in.
    device: serde_json::Value,
}

/// The current session. Extract it in handlers; changes are saved automatically.
#[derive(Clone)]
pub struct Session {
    inner: Arc<Mutex<Inner>>,
    store: Option<Arc<dyn SessionStore>>,
    /// Who sent this request with a Bearer token instead of the cookie.
    bearer: Option<Identity>,
}

/// What `account` found: who asks, and with what.
struct Account {
    user_id: String,
    /// The [`Device::id`] of this request.
    device: Option<String>,
    by_cookie: bool,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session").field("inner", &self.inner).finish_non_exhaustive()
    }
}

impl Session {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        match self.inner.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        }
    }

    /// A standalone session (for tests).
    pub fn new() -> Self {
        Self { inner: Arc::new(Mutex::new(Inner { id: random_token(24), is_new: true, ..Default::default() })), store: None, bearer: None }
    }

    /// The session id.
    pub fn id(&self) -> String {
        self.lock().id.clone()
    }

    /// Get a value.
    pub fn get<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        self.lock().data.get(key).and_then(|v| serde_json::from_value(v.clone()).ok())
    }

    /// Store a value.
    pub fn insert<T: Serialize + ?Sized>(&self, key: &str, value: &T) -> Result<()> {
        let v = serde_json::to_value(value)?;
        let mut g = self.lock();
        g.data.insert(key.to_string(), v);
        g.modified = true;
        Ok(())
    }

    /// Remove a value, returning it.
    pub fn remove<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        let mut g = self.lock();
        let v = g.data.remove(key);
        if v.is_some() {
            g.modified = true;
        }
        v.and_then(|v| serde_json::from_value(v).ok())
    }

    /// Whether a key exists.
    pub fn contains(&self, key: &str) -> bool {
        self.lock().data.contains_key(key)
    }

    /// Store a value for the *next* request only (e.g. "Saved!" messages).
    pub fn flash<T: Serialize + ?Sized>(&self, key: &str, value: &T) -> Result<()> {
        let v = serde_json::to_value(value)?;
        let mut g = self.lock();
        let flash = g.data.entry("_flash").or_insert_with(|| serde_json::Value::Object(Data::new()));
        if let Some(obj) = flash.as_object_mut() {
            obj.insert(key.to_string(), v);
        }
        g.modified = true;
        Ok(())
    }

    /// Show a short message on the next page: `session.toast("Saved!")?`.
    /// Every view with a `<body>` shows it, with nothing to add to the layout.
    pub fn toast(&self, message: impl std::fmt::Display) -> Result<()> {
        self.push_toast("success", &message.to_string())
    }

    /// Like [`toast`](Self::toast), for something that went wrong.
    pub fn toast_error(&self, message: impl std::fmt::Display) -> Result<()> {
        self.push_toast("error", &message.to_string())
    }

    fn push_toast(&self, kind: &str, message: &str) -> Result<()> {
        let toast = serde_json::json!({ "kind": kind, "message": message });
        let waiting = self.lock().data.get("_flash").and_then(|f| f.get("_toasts")).cloned();
        let toasts = match waiting {
            Some(serde_json::Value::Array(mut toasts)) => {
                toasts.push(toast);
                toasts
            }
            _ => vec![toast],
        };
        self.flash("_toasts", &toasts)
    }

    /// Read a value flashed by the previous request.
    pub fn get_flash<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        self.lock().flashed.get(key).and_then(|v| serde_json::from_value(v.clone()).ok())
    }

    /// Issue a new session id, keeping data (call after login to prevent fixation).
    pub fn regenerate(&self) {
        let mut g = self.lock();
        let old = std::mem::replace(&mut g.id, random_token(24));
        // Only the first id of the request is in the store and the cookie.
        if !g.is_new && g.previous_id.is_none() {
            g.previous_id = Some(old);
        }
        g.modified = true;
    }

    /// Clear all data and expire the cookie. Unless [`login`](Self::login)
    /// follows, what the request stores afterwards is not kept.
    pub fn destroy(&self) {
        let mut g = self.lock();
        g.data.clear();
        g.destroyed = true;
        g.modified = true;
    }

    /// Log an identity in: regenerates the id, issues a new CSRF token and
    /// stores the identity.
    pub fn login(&self, identity: &Identity) -> Result<()> {
        let identity = identity.clone().placed()?;
        self.regenerate();
        self.lock().destroyed = false;
        self.remove::<serde_json::Value>(crate::csrf::SESSION_KEY);
        let device = self.device();
        self.insert(DEVICE_KEY, &device)?;
        self.insert(AUTH_KEY, &identity)
    }

    /// What is kept about the device of this request.
    pub(crate) fn device(&self) -> serde_json::Value {
        match &self.lock().device {
            serde_json::Value::Null => device::seen(None, None, unix_now()),
            device => device.clone(),
        }
    }

    #[cfg(feature = "db")]
    pub(crate) fn database(&self) -> Option<&crate::DatabaseStore> {
        self.store.as_deref()?.database()
    }

    /// Log out: forget the identity and regenerate the id.
    pub fn logout(&self) {
        self.remove::<serde_json::Value>(AUTH_KEY);
        self.remove::<serde_json::Value>(REMEMBER_KEY);
        self.remove::<serde_json::Value>(DEVICE_KEY);
        self.regenerate();
    }

    /// "Remember me": call it after [`login`](Self::login) with what the
    /// visitor chose. With `true` the login lasts 30 days
    /// ([`remember_ttl`](SessionMiddleware::remember_ttl)), with `false` it
    /// ends when the browser closes.
    pub fn remember(&self, on: bool) -> Result<()> {
        self.insert(REMEMBER_KEY, &on)
    }

    /// Log the user out on every other device. This device stays logged in,
    /// under a new id, so a copy of its cookie stops working too.
    ///
    /// Needs sessions on the server: `database_sessions(key)` or a
    /// [`MemoryStore`].
    pub async fn logout_others(&self) -> Result<()> {
        let account = self.account()?;
        if account.by_cookie {
            self.logout_user(&account.user_id).await?;
            self.regenerate();
            return Ok(());
        }
        // An app with an access token: its own login has to stay.
        let Some(store) = &self.store else { return Ok(()) };
        for device in store.devices(&account.user_id).await? {
            if account.device.as_ref() != Some(&device.id) {
                store.destroy_device(&account.user_id, &device.id).await?;
            }
        }
        Ok(())
    }

    /// Where the user is logged in, the last used first. Apps that logged in
    /// with `Tokens` are in it too.
    ///
    /// Needs sessions on the server, like [`logout_others`](Self::logout_others).
    pub async fn devices(&self) -> Result<Vec<Device>> {
        let account = self.account()?;
        let Some(store) = &self.store else { return Ok(Vec::new()) };
        let mut devices = store.devices(&account.user_id).await?;
        for device in &mut devices {
            device.current = account.device.as_ref() == Some(&device.id);
        }
        devices.sort_by(|a, b| (b.current, b.last_active_at, &b.id).cmp(&(a.current, a.last_active_at, &a.id)));
        Ok(devices)
    }

    /// Log the user out on one device, by its [`Device::id`]. A `404` when it
    /// is not one of theirs, so nobody can log somebody else out.
    pub async fn logout_device(&self, id: &str) -> Result<()> {
        let account = self.account()?;
        if account.by_cookie && account.device.as_deref() == Some(id) {
            self.logout();
            return Ok(());
        }
        let ended = match &self.store {
            Some(store) => store.destroy_device(&account.user_id, id).await?,
            None => false,
        };
        if ended { Ok(()) } else { Err(Error::not_found("This device is not logged in")) }
    }

    /// Who asks. The Bearer token counts when the request has one.
    fn account(&self) -> Result<Account> {
        let own = self.identity();
        // Without a device, a token of the same user adds nothing to the cookie.
        let bearer = self.bearer.as_ref().filter(|b| b.device.is_some() || own.as_ref().is_none_or(|own| own.id != b.id));
        if bearer.is_some_and(|b| b.token.is_some()) {
            return Err(Error::forbidden("Log in to do this; an API token is not enough"));
        }
        match (bearer, own) {
            (Some(bearer), _) => Ok(Account { user_id: bearer.id.clone(), device: bearer.device.clone(), by_cookie: false }),
            (None, Some(own)) => Ok(Account { user_id: own.id, device: Some(device::hash(&self.id())), by_cookie: true }),
            (None, None) => Err(Error::unauthorized("Log in first")),
        }
    }

    /// Log a user out on every device, for example after a password reset.
    /// Needs sessions on the server, like [`logout_others`](Self::logout_others).
    pub async fn logout_user(&self, user_id: impl std::fmt::Display) -> Result<()> {
        match &self.store {
            Some(store) => store.destroy_user(&user_id.to_string()).await,
            None => Ok(()),
        }
    }

    /// The logged-in identity, if any.
    pub fn identity(&self) -> Option<Identity> {
        self.get(AUTH_KEY)
    }
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

impl FromRequestParts for Session {
    async fn from_request_parts(parts: &mut Parts) -> Result<Self> {
        let mut session = parts.extensions.get::<Session>().cloned().ok_or_else(|| {
            Error::internal("No session: add `.middleware(sessions(key))` to your app")
        })?;
        if parts.extensions.get::<FromSession>().is_none() {
            session.bearer = parts.extensions.get::<Identity>().cloned();
        }
        Ok(session)
    }
}

/// Marks an [`Identity`] that came from the session cookie (not a Bearer token).
#[derive(Clone, Copy, Debug)]
pub(crate) struct FromSession;

/// Session middleware configuration.
#[derive(Clone)]
pub struct SessionMiddleware {
    store: Arc<dyn SessionStore>,
    cookie_name: String,
    ttl: Duration,
    remember_ttl: Duration,
    anonymous_ttl: Duration,
    secure: bool,
    same_site: SameSite,
    domain: Option<String>,
}

/// Cookie-store sessions with a key (see [`SessionMiddleware`] for options).
pub fn sessions(key: Key) -> SessionMiddleware {
    SessionMiddleware::new(CookieStore::new(key))
}

impl SessionMiddleware {
    /// Sessions over any store.
    pub fn new(store: impl SessionStore + 'static) -> Self {
        Self {
            store: Arc::new(store),
            cookie_name: "chy_session".into(),
            ttl: Duration::from_secs(60 * 60 * 24 * 7),
            remember_ttl: Duration::from_secs(60 * 60 * 24 * 30),
            anonymous_ttl: Duration::from_secs(60 * 60 * 2),
            secure: !chyabrung_core::config::is_local(),
            same_site: SameSite::Lax,
            domain: None,
        }
    }
    /// Cookie name (default `chy_session`).
    pub fn cookie_name(mut self, n: impl Into<String>) -> Self {
        self.cookie_name = n.into();
        self
    }
    /// Lifetime of a logged-in session (default 7 days).
    pub fn ttl(mut self, ttl: Duration) -> Self {
        self.ttl = ttl;
        self
    }
    /// How long a login lasts after [`Session::remember`] with `true`
    /// (default 30 days).
    pub fn remember_ttl(mut self, ttl: Duration) -> Self {
        self.remember_ttl = ttl;
        self
    }
    /// Lifetime of a session nobody is logged in to, e.g. one holding only
    /// a CSRF token or a cart (default 2 hours, never longer than [`ttl`](Self::ttl)).
    /// Each change to the session starts the lifetime again.
    pub fn anonymous_ttl(mut self, ttl: Duration) -> Self {
        self.anonymous_ttl = ttl;
        self
    }
    /// Force the `Secure` flag (default: on everywhere except development and testing).
    pub fn secure(mut self, on: bool) -> Self {
        self.secure = on;
        self
    }
    /// `SameSite` attribute.
    pub fn same_site(mut self, s: SameSite) -> Self {
        self.same_site = s;
        self
    }
    /// Cookie domain (e.g. `.example.com` to share across subdomains).
    pub fn domain(mut self, d: impl Into<String>) -> Self {
        self.domain = Some(d.into());
        self
    }
}

/// Where a failed form's messages and values wait for the next page.
const FORM_KEY: &str = "_form";

/// The page a browser submitted this form from (`None` for API calls and
/// anything that is not a form). Only ever a path on this site.
fn form_page(req: &Request) -> Option<String> {
    let content_type = req.header("content-type")?.to_ascii_lowercase();
    let is_form = content_type.starts_with("application/x-www-form-urlencoded") || content_type.starts_with("multipart/form-data");
    if !is_form || !req.wants_html() {
        return None;
    }
    let referer: http::Uri = req.header("referer")?.parse().ok()?;
    let host = req.header("host").or_else(|| req.uri().authority().map(|a| a.as_str()))?;
    if !referer.authority()?.as_str().eq_ignore_ascii_case(host) {
        return None;
    }
    // One leading slash: `//evil.example` would leave the site.
    let path = referer.path_and_query()?.as_str().trim_start_matches(['/', '\\']);
    Some(format!("/{path}"))
}

/// Encrypts the state of live pages, for the user who is logged in.
fn live_sealer(key: Key, session: Session) -> Sealer {
    let (open_key, open_session) = (key.clone(), session.clone());
    let owner = |s: &Session, page: &str| {
        format!("{page} {}", s.identity().map(|i| i.id).unwrap_or_default())
    };
    Sealer {
        seal: Arc::new(move |state, page| key.encrypt(state, &owner(&session, page))),
        open: Arc::new(move |sealed, page| open_key.decrypt(sealed, &owner(&open_session, page))),
    }
}

async fn end(store: &dyn SessionStore, id: &str) {
    if let Err(e) = store.destroy(id).await {
        tracing::error!("failed to end a session: {}", e.message());
    }
}

impl Middleware for SessionMiddleware {
    fn handle(&self, mut req: Request, next: Next) -> BoxFuture<'static, Response> {
        let cfg = self.clone();
        Box::pin(async move {
            let cookie = Cookies::from_headers(req.headers()).get(&cfg.cookie_name).map(str::to_owned);
            let loaded = match &cookie {
                Some(c) => match cfg.store.load(c).await {
                    Ok(found) => found,
                    // Going on without the session would replace its cookie.
                    Err(e) => return e.into_response(),
                },
                None => None,
            };
            let mut inner = match loaded {
                Some((id, data)) => Inner { id, data, ..Default::default() },
                None => Inner { id: random_token(24), is_new: true, ..Default::default() },
            };
            inner.device = device::seen(req.header("user-agent"), chyabrung_core::visitor_ip(&req).map(|ip| ip.to_string()), unix_now());
            if let Some(serde_json::Value::Object(f)) = inner.data.remove("_flash") {
                inner.flashed = f;
                inner.modified = true;
            }
            if let Some(form) = inner.flashed.remove(FORM_KEY).and_then(|v| serde_json::from_value::<FormState>(v).ok()) {
                chyabrung_core::view::share_form(form.clone());
                req.extensions_mut().insert(form);
            }
            let session = Session { inner: Arc::new(Mutex::new(inner)), store: Some(cfg.store.clone()), bearer: None };
            req.extensions_mut().insert(session.clone());
            if let Some(key) = cfg.store.page_key() {
                req.extensions_mut()
                    .insert(live_sealer(key, session.clone()));
            }
            let read = session.clone();
            chyabrung_core::view::share_session(move |key| read.get_flash(key).or_else(|| read.get(key)));
            let submitted = SubmittedForm::default();
            let form_page = form_page(&req);
            if form_page.is_some() {
                req.extensions_mut().insert(submitted.clone());
            }
            if let Some(mut identity) = session.identity() {
                if req.extensions().get::<Identity>().is_none() {
                    if let Err(e) = chyabrung_core::tenant::admit(identity.tenant.as_deref()) {
                        return e.into_response();
                    }
                    // Give role permissions from a `Roles` registry, as `authenticate()` does.
                    if let Some(roles) = app_context(req.extensions()).and_then(|c| c.state().get::<Roles>()) {
                        roles.expand(&mut identity);
                    }
                    chyabrung_core::view::share("auth", &identity);
                    req.extensions_mut().insert(identity);
                    req.extensions_mut().insert(FromSession);
                }
            }
            let mut res = next(req).await;

            // A browser form with invalid input: back to the form, with the messages.
            if let Some(page) = form_page {
                let failure = res.extensions().get::<ErrorReport>().and_then(|r| FormState::from_failure(r, &submitted));
                if let Some(form) = failure {
                    if session.flash(FORM_KEY, &form).is_ok() {
                        res = Redirect::to(page).into_response();
                    }
                }
            }

            let (id, prev, data, modified, destroyed) = {
                let g = session.lock();
                (g.id.clone(), g.previous_id.clone(), g.data.clone(), g.modified, g.destroyed)
            };
            if let Some(p) = prev {
                end(&*cfg.store, &p).await;
            }
            let base = |c: Cookie| {
                let c = c.http_only(true).secure(cfg.secure).same_site(cfg.same_site);
                match &cfg.domain {
                    Some(d) => c.domain(d.clone()),
                    None => c,
                }
            };
            if destroyed {
                end(&*cfg.store, &id).await;
                base(Cookie::removal(cfg.cookie_name.clone())).apply(&mut res);
            } else if modified {
                let remember = data.get(REMEMBER_KEY).and_then(serde_json::Value::as_bool).filter(|_| data.contains_key(AUTH_KEY));
                let ttl = match remember {
                    Some(true) => cfg.remember_ttl,
                    _ if data.contains_key(AUTH_KEY) => cfg.ttl,
                    _ => cfg.anonymous_ttl.min(cfg.ttl),
                };
                match cfg.store.save(&id, &data, ttl).await {
                    Ok(value) => {
                        let cookie = Cookie::new(cfg.cookie_name.clone(), value);
                        // Without an age, the browser drops it when it closes.
                        base(if remember == Some(false) { cookie } else { cookie.max_age(ttl) }).apply(&mut res);
                    }
                    Err(e) if e.code() == ENDED => tracing::debug!("the session ended while this request ran"),
                    Err(e) => tracing::error!("failed to save session: {e}"),
                }
            }
            res
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(logged_in: bool) -> Data {
        let mut d = Data::new();
        d.insert("_csrf".into(), "t".into());
        if logged_in {
            d.insert(AUTH_KEY.into(), serde_json::json!({ "id": "1" }));
        }
        d
    }

    #[tokio::test]
    async fn a_slow_request_cannot_undo_a_logout() {
        let store = MemoryStore::new(Key::generate());
        let ttl = Duration::from_secs(3600);
        let cookie = store.save("a", &data(true), ttl).await.unwrap();
        let (id, slow) = store.load(&cookie).await.unwrap().unwrap();
        store.destroy("a").await.unwrap();
        assert_eq!(store.save(&id, &slow, ttl).await.unwrap_err().code(), ENDED);
        assert!(store.load(&cookie).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn ended_sessions_do_not_fill_the_memory() {
        let store = MemoryStore::new(Key::generate()).max_sessions(10);
        for id in 0..100 {
            store.destroy(&id.to_string()).await.unwrap();
        }
        assert!(store.ended.lock().unwrap().len() <= 10);
        assert_eq!(store.save("99", &data(true), Duration::from_secs(60)).await.unwrap_err().code(), ENDED, "the latest are kept");
    }

    #[tokio::test]
    async fn the_old_session_ends_however_often_the_id_changes() {
        use chyabrung_core::prelude::*;
        let store = MemoryStore::new(Key::generate());
        let app = App::bare()
            .middleware(SessionMiddleware::new(store.clone()))
            .routes(|route| {
                route.get("/twice", |s: Session| async move {
                    s.logout();
                    s.login(&Identity::new("2")).unwrap();
                    "ok"
                });
                route.get("/again", |s: Session| async move {
                    s.destroy();
                    s.login(&Identity::new("3")).unwrap();
                    "ok"
                });
            })
            .into_service()
            .unwrap();
        let ttl = Duration::from_secs(3600);
        for (path, user) in [("/twice", "2"), ("/again", "3")] {
            let old = store.save(path, &data(true), ttl).await.unwrap();
            let req = http::Request::builder()
                .uri(path)
                .header(http::header::COOKIE, format!("chy_session={old}"))
                .body(chyabrung_core::Body::empty())
                .unwrap();
            let res = app.call(req).await;
            assert!(store.load(&old).await.unwrap().is_none(), "{path}: the old cookie still works");
            let set = res.headers()[http::header::SET_COOKIE].to_str().unwrap();
            let new = set.split(';').next().unwrap().trim_start_matches("chy_session=");
            let (_, now) = store.load(new).await.unwrap().expect("the new session was not kept");
            assert_eq!(now[AUTH_KEY]["id"], user);
        }
    }

    #[tokio::test]
    async fn memory_store_is_bounded_and_keeps_logged_in_users() {
        let store = MemoryStore::new(Key::generate()).max_sessions(100);
        let ttl = Duration::from_secs(3600);
        store.save("user", &data(true), ttl).await.unwrap();
        for i in 0..1_000 {
            store.save(&format!("bot{i}"), &data(false), ttl).await.unwrap();
        }
        assert!(store.len() <= 100);
        let cookie = store.key.sign("user");
        assert!(store.load(&cookie).await.unwrap().is_some(), "the logged-in session was evicted");
    }
}
