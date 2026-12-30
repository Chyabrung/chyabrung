//! API tokens: named keys users make for their scripts and apps, and revoke.
//!
//! `chy make:api-tokens` adds everything to an app. The pieces:
//!
//! ```ignore
//! let new = ApiToken::create(user.id, "My laptop").await?;
//! new.token;                                   // show it once, it is only kept as a hash
//!
//! ApiToken::create(user.id, "Backups").permissions(["posts.read"]).expires_in(90.days()).await?;
//! ApiToken::list(user.id).await?;              // names, last use, expiry
//! ApiToken::revoke(user.id, id).await?;        // stops working at once
//!
//! // Accept them as `Authorization: Bearer chy_...`:
//! App::new().middleware(authenticate().jwt(jwt).api_tokens(User::identity));
//! ```

use crate::crypto::random_token;
use crate::guard::TOKEN_PREFIX;
use crate::identity::{Identity, TokenGrant};
use crate::policy::AuthUser;
use chyabrung_core::time::Timestamp;
use chyabrung_core::{Error, Result, ValidationErrors};
use chyabrung_db::{Db, QueryBuilder, Schema};
use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::fmt::Display;
use std::future::IntoFuture;
use std::time::Duration;

const TABLE: &str = "api_tokens";
/// The last use is written at most this often.
const USED_EVERY_MS: i64 = 60 * 1000;

/// Migration functions for the `api_tokens` table. A migration file holds
/// just this line:
///
/// ```ignore
/// chyabrung::auth::api_tokens::tables!();
/// ```
pub use crate::__api_token_tables as tables;

#[doc(hidden)]
pub use chyabrung_db::Schema as TableSchema;

#[doc(hidden)]
#[macro_export]
macro_rules! __api_token_tables {
    () => {
        pub fn up(schema: &mut $crate::api_tokens::TableSchema) {
            $crate::api_tokens::create_tables(schema)
        }

        pub fn down(schema: &mut $crate::api_tokens::TableSchema) {
            $crate::api_tokens::drop_tables(schema)
        }
    };
}

/// Create the `api_tokens` table (used by [`tables!`]).
pub fn create_tables(schema: &mut Schema) {
    schema.create(TABLE, |table| {
        table.id();
        table.string("user_id").index();
        table.string("name");
        table.string("token_hash").unique();
        table.text("permissions").nullable();
        table.timestamp("last_used_at").nullable();
        table.timestamp("expires_at").nullable();
        table.timestamp("created_at");
    });
}

/// Drop the `api_tokens` table (used by [`tables!`]).
pub fn drop_tables(schema: &mut Schema) {
    schema.drop_if_exists(TABLE);
}

/// A token as its owner sees it in a list, without the secret. See the
/// [module docs](self).
#[derive(Debug, Clone, Serialize)]
pub struct ApiToken {
    /// The id, for [`revoke`](Self::revoke).
    pub id: i64,
    /// The name its owner gave it.
    pub name: String,
    /// The only permissions it has, or `None` for everything its owner may do.
    pub permissions: Option<Vec<String>>,
    /// When it was last used, to the minute.
    pub last_used_at: Option<Timestamp>,
    /// When it stops working.
    pub expires_at: Option<Timestamp>,
    /// When it was made.
    pub created_at: Timestamp,
}

/// A token that was just made.
#[derive(Debug, Clone, Serialize)]
pub struct NewApiToken {
    /// The secret. Show it now: it cannot be read again.
    pub token: String,
    /// Its name and the rest.
    #[serde(flatten)]
    pub info: ApiToken,
}

#[derive(Deserialize)]
struct Row {
    id: i64,
    user_id: String,
    name: String,
    permissions: Option<String>,
    last_used_at: Option<Timestamp>,
    expires_at: Option<Timestamp>,
    created_at: Timestamp,
}

impl Row {
    fn into_token(self) -> Result<ApiToken> {
        let permissions = self.permissions.as_deref().map(serde_json::from_str).transpose()?;
        Ok(ApiToken { id: self.id, name: self.name, permissions, last_used_at: self.last_used_at, expires_at: self.expires_at, created_at: self.created_at })
    }
}

/// Makes a token when awaited. See [`ApiToken::create`].
#[derive(Debug)]
#[must_use = "add `.await?` to make the token"]
pub struct CreateToken {
    user_id: String,
    name: String,
    permissions: Option<Vec<String>>,
    expires_in: Option<Duration>,
}

impl CreateToken {
    /// Allow only these permissions, like `posts.read` or `posts.*`. The token
    /// can never do more than its owner.
    pub fn permissions<P: Into<String>>(mut self, permissions: impl IntoIterator<Item = P>) -> Self {
        self.permissions = Some(permissions.into_iter().map(Into::into).collect());
        self
    }

    /// Stop working after this time.
    pub fn expires_in(mut self, time: Duration) -> Self {
        self.expires_in = Some(time);
        self
    }

    async fn save(self) -> Result<NewApiToken> {
        let name = self.name.trim();
        if name.is_empty() || name.chars().count() > 255 {
            let mut errors = ValidationErrors::new();
            let problem = if name.is_empty() { "Give the token a name." } else { "Use a shorter name." };
            errors.add("name", problem);
            return Err(errors.into());
        }
        let token = format!("{TOKEN_PREFIX}{}", random_token(32));
        let now = chyabrung_core::now().timestamp();
        let expires_at = match self.expires_in {
            Some(time) => Some(now.checked_add(time).map_err(|_| Error::internal("The token would expire too far in the future"))?),
            None => None,
        };
        let id = rows()?
            .insert_get_id(&json!({
                "user_id": self.user_id,
                "name": name,
                "token_hash": hash(&token),
                "permissions": self.permissions.as_ref().map(serde_json::to_string).transpose()?,
                "expires_at": expires_at,
                "created_at": now,
            }))
            .await?;
        let info = ApiToken { id, name: name.to_string(), permissions: self.permissions, last_used_at: None, expires_at, created_at: now };
        Ok(NewApiToken { token, info })
    }
}

impl IntoFuture for CreateToken {
    type Output = Result<NewApiToken>;
    type IntoFuture = BoxFuture<'static, Self::Output>;
    fn into_future(self) -> Self::IntoFuture {
        Box::pin(self.save())
    }
}

impl ApiToken {
    /// Make a token for a user: `ApiToken::create(user.id, "My laptop").await?`.
    pub fn create(user_id: impl Display, name: impl Into<String>) -> CreateToken {
        CreateToken { user_id: user_id.to_string(), name: name.into(), permissions: None, expires_in: None }
    }

    /// The tokens of a user, newest first.
    pub async fn list(user_id: impl Display) -> Result<Vec<ApiToken>> {
        let rows: Vec<Row> = rows()?.where_("user_id", user_id.to_string()).order_by_desc("id").get().await?;
        rows.into_iter().map(Row::into_token).collect()
    }

    /// Make a token of this user useless, at once. A `404` when the user has
    /// no token with this id, so nobody can revoke someone else's.
    pub async fn revoke(user_id: impl Display, id: i64) -> Result<()> {
        match rows()?.where_("id", id).where_("user_id", user_id.to_string()).delete().await? {
            0 => Err(Error::not_found("This token does not exist")),
            _ => Ok(()),
        }
    }

    /// Revoke every token of a user, e.g. after a password change. Returns how many.
    pub async fn revoke_all(user_id: impl Display) -> Result<u64> {
        rows()?.where_("user_id", user_id.to_string()).delete().await
    }
}

fn rows() -> Result<QueryBuilder> {
    Ok(Db::current()?.table(TABLE))
}

/// A token is random and long, so a plain hash cannot be guessed back.
fn hash(token: &str) -> String {
    Sha256::digest(token.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// The owner of a token, as they are now, and what the token allows.
pub(crate) async fn verify<U: AuthUser>(token: &str) -> Result<(U, TokenGrant)> {
    let invalid = || Error::unauthorized("This API token is not valid").with_code("invalid_token");
    let row: Row = rows()?.where_("token_hash", hash(token)).first().await?.ok_or_else(invalid)?;
    let now = chyabrung_core::now().timestamp();
    if row.expires_at.is_some_and(|at| at <= now) {
        return Err(Error::unauthorized("This API token has expired").with_code("token_expired"));
    }
    let user = U::load(&Identity::new(&row.user_id)).await?.ok_or_else(invalid)?;
    let written = row.last_used_at.is_some_and(|at| now.as_millisecond() - at.as_millisecond() < USED_EVERY_MS);
    if !written {
        if let Err(e) = rows()?.where_("id", row.id).update(&json!({ "last_used_at": now })).await {
            tracing::warn!("could not save the last use of an API token: {}", e.message());
        }
    }
    let token = row.into_token()?;
    Ok((user, TokenGrant { id: token.id, permissions: token.permissions }))
}
