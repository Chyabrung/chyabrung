//! Login for apps that keep tokens instead of cookies, such as a mobile app:
//! a short access token (a [`Jwt`]) and a refresh token that gets the next one.
//!
//! ```ignore
//! async fn token(tokens: Tokens, input: LoginRequest) -> Result<Json<TokenPair>> {
//!     let user = check_login(input).await?;
//!     Ok(Json(tokens.login(&user.identity()).await?))
//! }
//!
//! async fn refresh(tokens: Tokens, input: RefreshTokenRequest) -> Result<Json<TokenPair>> {
//!     Ok(Json(tokens.refresh(&input.refresh_token, User::identity).await?))
//! }
//! ```
//!
//! Each refresh token works once. When an old one comes back, somebody has a
//! copy of it, and the login ends for both. A login is a row of the table
//! `sessions`, so [`Session::devices`], [`Session::logout_others`] and
//! [`Session::logout_user`] know it too.

use crate::crypto::{constant_time_eq, random_token, Key};
use crate::device::{hash, DEVICE_KEY};
use crate::identity::Identity;
use crate::jwt::Jwt;
use crate::policy::AuthUser;
use crate::session::{unix_now, Session};
use crate::session_table::{explain, DatabaseStore, TABLE};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use chyabrung_core::{Error, FromRequestParts, Result};
use chyabrung_db::QueryBuilder;
use http::request::Parts;
use serde::{Deserialize, Serialize};

/// What every refresh token starts with.
const PREFIX: &str = "chyr_";

/// How long an app may send the last token again, in seconds: the answer may
/// have been lost on the way, or two of its requests refreshed at once. It
/// gets the same new token again, never a second one.
const RETRY: i64 = 30;

/// What an app gets when its user logs in or it refreshes.
#[derive(Clone, Serialize)]
pub struct TokenPair {
    /// For `Authorization: Bearer ...`, until it expires.
    pub access_token: String,
    /// Gets the next pair, once.
    pub refresh_token: String,
    /// Always `Bearer`.
    pub token_type: &'static str,
    /// How many seconds the access token works.
    pub expires_in: u64,
}

impl std::fmt::Debug for TokenPair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokenPair").field("expires_in", &self.expires_in).finish_non_exhaustive()
    }
}

/// Logs apps in with tokens. Take it in a handler: `tokens: Tokens`. See the
/// [module docs](self).
///
/// Needs `database_sessions(key)` and a `Jwt` in `.state(jwt)`.
#[derive(Debug, Clone)]
pub struct Tokens {
    jwt: Jwt,
    session: Session,
}

impl FromRequestParts for Tokens {
    async fn from_request_parts(parts: &mut Parts) -> Result<Self> {
        let jwt = Jwt::from_request_parts(parts).await?;
        let session = Session::from_request_parts(parts).await?;
        Ok(Self { jwt, session })
    }
}

#[derive(Deserialize)]
struct Row {
    user_id: String,
    refresh_hash: String,
    last_active_at: i64,
}

/// A refresh token: which login it belongs to, and the secret that changes.
struct Parsed<'a> {
    login: &'a str,
    secret: &'a str,
}

impl<'a> Parsed<'a> {
    fn new(token: &'a str) -> Option<Self> {
        let (login, secret) = token.trim().strip_prefix(PREFIX)?.split_once('.')?;
        Some(Self { login, secret })
    }

    fn id(&self) -> String {
        row_id(self.login)
    }

    /// The secret after this one. It follows from this one and the key, so
    /// sending a token twice gives the same answer and nothing has to be kept.
    fn next(&self, key: &Key) -> String {
        URL_SAFE_NO_PAD.encode(key.derive("refresh-token").sign_bytes(format!("{}.{}", self.login, self.secret).as_bytes()))
    }
}

fn row_id(login: &str) -> String {
    hash(&format!("refresh:{login}"))
}

fn ended() -> Error {
    Error::unauthorized("This login has ended. Log in again").with_code("login_ended")
}

impl Tokens {
    fn store(&self) -> Result<&DatabaseStore> {
        self.session.database().ok_or_else(|| {
            Error::internal("Refresh tokens need sessions in the database: add `.middleware(database_sessions(key))` to your app")
        })
    }

    fn pair(&self, mut identity: Identity, id: String, login: &str, secret: &str) -> Result<TokenPair> {
        identity.device = Some(id);
        Ok(TokenPair {
            access_token: self.jwt.issue_identity(&identity)?,
            refresh_token: format!("{PREFIX}{login}.{secret}"),
            token_type: "Bearer",
            expires_in: self.jwt.access_ttl().as_secs(),
        })
    }

    fn expires_at(&self, now: u64) -> i64 {
        i64::try_from(now.saturating_add(self.jwt.longest_login().as_secs())).unwrap_or(i64::MAX)
    }

    /// Log a user in, after you checked the password. The app keeps both
    /// tokens; the user sees it in [`Session::devices`].
    pub async fn login(&self, identity: &Identity) -> Result<TokenPair> {
        if identity.token.is_some() {
            return Err(Error::forbidden("An API token cannot log in"));
        }
        let identity = &identity.clone().placed()?;
        let store = self.store()?;
        let (login, secret) = (random_token(24), random_token(32));
        let (id, now) = (row_id(&login), unix_now());
        let db = store.db()?;
        store.sweep(&db, now).await.map_err(explain)?;
        let row = serde_json::json!({
            "id": id,
            "user_id": identity.id,
            "data": serde_json::json!({ DEVICE_KEY: self.session.device() }).to_string(),
            "refresh_hash": hash(&secret),
            "last_active_at": now,
            "expires_at": self.expires_at(now),
            "ended": false,
        });
        db.table(TABLE).insert(&row).await.map_err(explain)?;
        self.pair(identity.clone(), id, &login, &secret)
    }

    /// Trade a refresh token for a new pair. The user is loaded again, so a
    /// changed role counts from now on and a deleted account is logged out.
    ///
    /// A `401` with the code `login_ended` means: show the login.
    pub async fn refresh<U: AuthUser>(&self, refresh_token: &str, identity: impl Fn(&U) -> Identity + Send + Sync) -> Result<TokenPair> {
        let store = self.store()?;
        let token = Parsed::new(refresh_token).ok_or_else(ended)?;
        let id = token.id();
        let next = token.next(self.jwt.key());
        let row = self.find(&id).await?.ok_or_else(ended)?;
        let Some(user) = U::load(&Identity::new(&row.user_id)).await? else {
            store.end("id", &id).await?;
            return Err(ended());
        };
        let sent = hash(token.secret);
        if constant_time_eq(&row.refresh_hash, &sent) {
            let now = unix_now();
            let new = serde_json::json!({ "refresh_hash": hash(&next), "last_active_at": now, "expires_at": self.expires_at(now) });
            // Of two requests with the same token, only one changes the row.
            if self.live(&id)?.where_("refresh_hash", sent).update(&new).await? > 0 {
                return self.pair(identity(&user), id, token.login, &next);
            }
        }
        // Not the newest token: fine for the one before it, for a moment.
        let row = self.find(&id).await?.ok_or_else(ended)?;
        let just_now = unix_now() as i64 - row.last_active_at <= RETRY;
        if just_now && constant_time_eq(&row.refresh_hash, &hash(&next)) {
            return self.pair(identity(&user), id, token.login, &next);
        }
        tracing::warn!(user = %row.user_id, "an old refresh token was used again, so its login was ended");
        store.end("id", &id).await?;
        Err(ended())
    }

    /// Log this app out. Fine to call with a token that has already ended.
    /// The access token works until it expires.
    pub async fn logout(&self, refresh_token: &str) -> Result<()> {
        match Parsed::new(refresh_token) {
            Some(token) => self.store()?.end("id", &token.id()).await,
            None => Ok(()),
        }
    }

    fn live(&self, id: &str) -> Result<QueryBuilder> {
        Ok(self.store()?.live()?.where_("id", id))
    }

    async fn find(&self, id: &str) -> Result<Option<Row>> {
        self.live(id)?.where_not_null("refresh_hash").first().await.map_err(explain)
    }
}
