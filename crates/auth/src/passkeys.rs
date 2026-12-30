//! Passkeys: log in with a fingerprint, a face or the PIN of a device.
//!
//! `chy make:passkeys` adds everything to an app. The pieces:
//!
//! ```ignore
//! // Adding one, for a user who is logged in:
//! let options = Passkey::setup(user.id, &user.email).await?;            // JSON for the browser
//! Passkey::confirm(user.id, "My laptop", &input.credential).await?;     // what the browser made of it
//!
//! // Logging in, without a name or a password:
//! let options = Passkey::challenge().await?;
//! let user: User = Passkey::user(&input.credential).await?;
//! session.login(&user.identity())?;
//!
//! Passkey::list(user.id).await?;
//! Passkey::remove(user.id, id).await?;
//! ```
//!
//! In a view, `<form method="post" action="/passkey" chy:passkey="/passkey/options">`
//! asks the browser and sends its answer as the field `credential`.
//!
//! The server only keeps public keys. Every challenge works once, for five
//! minutes, and only on the address of the site (`APP_URL`).

use crate::identity::Identity;
use crate::policy::AuthUser;
use chyabrung_core::time::Timestamp;
use chyabrung_core::{clock, seo, Error, Result, ValidationErrors};
use chyabrung_db::{Db, QueryBuilder, Schema};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fmt::Display;
use std::time::Duration;
use webauthn_rs::prelude::{
    DiscoverableAuthentication, Passkey as Credential, PasskeyRegistration, PublicKeyCredential, RegisterPublicKeyCredential, Url, Uuid, Webauthn,
    WebauthnBuilder, WebauthnError,
};

const TABLE: &str = "passkeys";
const CHALLENGES: &str = "passkey_challenges";
const TIME: Duration = Duration::from_secs(5 * 60);

/// Migration functions for the tables `passkeys` and `passkey_challenges`. A
/// migration file holds just this line:
///
/// ```ignore
/// chyabrung::auth::passkeys::tables!();
/// ```
pub use crate::__passkey_tables as tables;

#[doc(hidden)]
pub use chyabrung_db::Schema as TableSchema;

#[doc(hidden)]
#[macro_export]
macro_rules! __passkey_tables {
    () => {
        pub fn up(schema: &mut $crate::passkeys::TableSchema) {
            $crate::passkeys::create_tables(schema)
        }

        pub fn down(schema: &mut $crate::passkeys::TableSchema) {
            $crate::passkeys::drop_tables(schema)
        }
    };
}

/// Create the tables (used by [`tables!`]).
pub fn create_tables(schema: &mut Schema) {
    schema.create(TABLE, |table| {
        table.id();
        table.string("user_id").index();
        table.string("name");
        table.string("handle");
        table.string("credential_hash").unique();
        table.text("credential");
        table.timestamp("last_used_at").nullable();
        table.timestamp("created_at");
    });
    schema.create(CHALLENGES, |table| {
        table.id();
        table.string("challenge").unique();
        table.string("user_id").nullable();
        table.text("state");
        table.big_integer("expires_at").index();
    });
}

/// Drop the tables (used by [`tables!`]).
pub fn drop_tables(schema: &mut Schema) {
    schema.drop_if_exists(CHALLENGES);
    schema.drop_if_exists(TABLE);
}

/// A passkey as its owner sees it in a list. See the [module docs](self).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Passkey {
    /// The id, for [`remove`](Self::remove).
    pub id: i64,
    /// The name its owner gave it.
    pub name: String,
    /// When it was last used to log in.
    pub last_used_at: Option<Timestamp>,
    /// When it was added.
    pub created_at: Timestamp,
}

#[derive(Deserialize)]
struct Row {
    id: i64,
    user_id: String,
    handle: String,
    credential: String,
}

/// What the server remembers while someone adds a passkey.
#[derive(Serialize, Deserialize)]
struct Adding {
    handle: Uuid,
    state: PasskeyRegistration,
}

impl Passkey {
    /// Start adding a passkey for a user who is logged in. `account` is the
    /// name the device shows next to it, usually the email. Send the result
    /// to the browser as JSON.
    pub async fn setup(user_id: impl Display, account: &str) -> Result<Value> {
        let user = user_id.to_string();
        let mine: Vec<Row> = rows()?.where_("user_id", user.as_str()).order_by("id").get().await?;
        let handle = match mine.first() {
            Some(row) => read_handle(row)?,
            None => Uuid::new_v4(),
        };
        let known = mine.iter().map(|row| Ok(serde_json::from_str::<Credential>(&row.credential)?.cred_id().clone())).collect::<Result<Vec<_>>>()?;
        let (options, state) = site()?.start_passkey_registration(handle, account, account, Some(known)).map_err(broken)?;
        let mut options = serde_json::to_value(options)?;
        // Kept on the device together with the account, so logging in needs no name.
        options["publicKey"]["authenticatorSelection"]["residentKey"] = json!("required");
        options["publicKey"]["authenticatorSelection"]["requireResidentKey"] = json!(true);
        remember(&options, Some(&user), &Adding { handle, state }).await?;
        Ok(options)
    }

    /// Finish adding a passkey: `credential` is the answer of the browser, as
    /// JSON or as the text of it. `name` helps its owner tell passkeys apart.
    pub async fn confirm(user_id: impl Display, name: &str, credential: &(impl Serialize + ?Sized)) -> Result<Passkey> {
        let user = user_id.to_string();
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 255 {
            let problem = if name.is_empty() { "Give the passkey a name." } else { "Use a shorter name." };
            return Err(invalid("name", problem));
        }
        let answer: RegisterPublicKeyCredential = read(credential)?;
        let adding: Adding = take(&answer.response.client_data_json, Some(&user)).await?;
        let made = site()?.finish_passkey_registration(&answer, &adding.state).map_err(refused)?;
        let hash = hash(made.cred_id().as_ref());
        let row = json!({
            "user_id": user,
            "name": name,
            "handle": adding.handle.to_string(),
            "credential_hash": hash,
            "credential": serde_json::to_string(&made)?,
            "created_at": chyabrung_core::now().timestamp(),
        });
        if rows()?.insert_or_ignore(&[row]).await? == 0 {
            return Err(invalid("credential", "This passkey was added before."));
        }
        rows()?.where_("credential_hash", hash).first().await?.ok_or_else(|| Error::internal("Could not save the passkey"))
    }

    /// Start a login. Send the result to the browser as JSON.
    pub async fn challenge() -> Result<Value> {
        let (options, state) = site()?.start_discoverable_authentication().map_err(broken)?;
        let mut options = serde_json::to_value(options)?;
        // Without this the browser would wait for a name field instead of asking.
        if let Some(options) = options.as_object_mut() {
            options.remove("mediation");
        }
        remember(&options, None, &state).await?;
        Ok(options)
    }

    /// Check the answer of the browser to a [`challenge`](Self::challenge) and
    /// load the user: `let user: User = Passkey::user(&input.credential).await?`.
    /// Nobody is logged in yet: call `session.login`, or make a token.
    ///
    /// The device checked a finger, a face or a PIN, so this counts as two
    /// factors: no code from `TwoFactor` is needed after it.
    pub async fn user<U: AuthUser>(credential: &(impl Serialize + ?Sized)) -> Result<U> {
        let id = Self::verify(credential).await?;
        U::load(&Identity::new(id)).await?.ok_or_else(|| invalid("credential", "This account does not exist any more."))
    }

    /// Like [`user`](Self::user), but returns only the id of the user. It does
    /// not look whether the account still exists.
    pub async fn verify(credential: &(impl Serialize + ?Sized)) -> Result<String> {
        let answer: PublicKeyCredential = read(credential)?;
        let state: DiscoverableAuthentication = take(&answer.response.client_data_json, None).await?;
        let unknown = || invalid("credential", "This passkey is not known here. It may have been removed from your account.");
        let row: Row = rows()?.where_("credential_hash", hash(answer.get_credential_id())).first().await?.ok_or_else(unknown)?;
        let site = site()?;
        let (handle, _) = site.identify_discoverable_authentication(&answer).map_err(refused)?;
        if handle != read_handle(&row)? {
            return Err(unknown());
        }
        let mut key: Credential = serde_json::from_str(&row.credential)?;
        let result = site.finish_discoverable_authentication_v2(&answer, state, &key).map_err(refused)?;
        key.update_credential(&result);
        rows()?
            .where_("id", row.id)
            .update(&json!({ "credential": serde_json::to_string(&key)?, "last_used_at": chyabrung_core::now().timestamp() }))
            .await?;
        Ok(row.user_id)
    }

    /// The passkeys of a user, newest first.
    pub async fn list(user_id: impl Display) -> Result<Vec<Passkey>> {
        rows()?.where_("user_id", user_id.to_string()).order_by_desc("id").get().await
    }

    /// Remove a passkey of this user. A `404` when the user has none with this
    /// id, so nobody can remove someone else's.
    pub async fn remove(user_id: impl Display, id: i64) -> Result<()> {
        match rows()?.where_("id", id).where_("user_id", user_id.to_string()).delete().await? {
            0 => Err(Error::not_found("This passkey does not exist")),
            _ => Ok(()),
        }
    }

    /// Remove every passkey of a user, e.g. together with the account. Returns
    /// how many.
    pub async fn remove_all(user_id: impl Display) -> Result<u64> {
        let user = user_id.to_string();
        challenges()?.where_("user_id", user.as_str()).delete().await?;
        rows()?.where_("user_id", user).delete().await
    }
}

fn rows() -> Result<QueryBuilder> {
    Ok(Db::current()?.table(TABLE))
}

fn challenges() -> Result<QueryBuilder> {
    Ok(Db::current()?.table(CHALLENGES))
}

/// Credential ids can be longer than an indexed column.
fn hash(id: &[u8]) -> String {
    Sha256::digest(id).iter().map(|b| format!("{b:02x}")).collect()
}

fn read_handle(row: &Row) -> Result<Uuid> {
    Uuid::parse_str(&row.handle).map_err(|_| Error::internal("A row of the `passkeys` table has a broken handle"))
}

/// The site passkeys are for: they work on this address and no other.
fn site() -> Result<Webauthn> {
    let address = seo::site_url().ok_or_else(|| Error::internal("Passkeys need the address of the site: set APP_URL, e.g. APP_URL=https://example.com"))?;
    let url = Url::parse(&address).map_err(|_| Error::internal(format!("APP_URL is not an address: `{address}`")))?;
    let Some(domain) = url.domain().map(str::to_owned) else {
        let port = url.port().map(|p| format!(":{p}")).unwrap_or_default();
        return Err(Error::bad_request(format!("Passkeys do not work on an IP address. Open {}://localhost{port} instead.", url.scheme())));
    };
    let name = chyabrung_core::config::env_value("APP_NAME").unwrap_or_else(|| "Chyabrung".into());
    WebauthnBuilder::new(&domain, &url).and_then(|b| b.rp_name(&name).timeout(TIME).build()).map_err(broken)
}

/// Keep the state of a challenge on the server. The browser sends the
/// challenge back inside its signed answer.
async fn remember(options: &Value, user: Option<&str>, state: &impl Serialize) -> Result<()> {
    let challenge = options["publicKey"]["challenge"].as_str().ok_or_else(|| Error::internal("The passkey options have no challenge"))?;
    let now = clock::now_ms();
    challenges()?.where_op("expires_at", "<=", now).delete().await?;
    let row = json!({
        "challenge": challenge,
        "user_id": user,
        "state": serde_json::to_string(state)?,
        "expires_at": now + TIME.as_millis() as i64,
    });
    challenges()?.insert_get_id(&row).await?;
    Ok(())
}

/// The state of the challenge in an answer, for this user. Each works once:
/// of two requests with the same answer, only one deletes the row.
async fn take<T: DeserializeOwned>(client_data: &[u8], user: Option<&str>) -> Result<T> {
    #[derive(Deserialize)]
    struct ClientData {
        challenge: String,
    }
    #[derive(Deserialize)]
    struct Kept {
        id: i64,
        state: String,
    }
    let late = || invalid("credential", "This took too long. Please try again.");
    let ClientData { challenge } = serde_json::from_slice(client_data).map_err(|_| unreadable())?;
    let query = challenges()?.where_("challenge", challenge).where_op("expires_at", ">", clock::now_ms());
    let query = match user {
        Some(user) => query.where_("user_id", user),
        None => query.where_null("user_id"),
    };
    let kept: Kept = query.first().await?.ok_or_else(late)?;
    if challenges()?.where_("id", kept.id).delete().await? != 1 {
        return Err(late());
    }
    Ok(serde_json::from_str(&kept.state)?)
}

/// A form sends the answer as text, an API as JSON.
fn read<T: DeserializeOwned>(credential: &(impl Serialize + ?Sized)) -> Result<T> {
    let parsed = match serde_json::to_value(credential)? {
        Value::String(text) => serde_json::from_str(&text),
        value => serde_json::from_value(value),
    };
    parsed.map_err(|_| unreadable())
}

fn unreadable() -> Error {
    invalid("credential", "The browser did not send a passkey. Please try again.")
}

fn invalid(field: &str, problem: &str) -> Error {
    let mut errors = ValidationErrors::new();
    errors.add(field, problem);
    errors.into()
}

/// The answer of a browser that is not right.
fn refused(error: WebauthnError) -> Error {
    match error {
        WebauthnError::InvalidRPOrigin => tracing::warn!("a passkey was used on another address than APP_URL: they must be the same, with `www.` and the port"),
        error => tracing::warn!("a passkey was refused: {error}"),
    }
    invalid("credential", "This passkey could not be checked. Please try again.")
}

fn broken(error: WebauthnError) -> Error {
    Error::internal(format!("Passkeys cannot start: {error}"))
}
