//! Two-factor authentication with authenticator apps and recovery codes.
//!
//! `chy make:two-factor` adds everything to an app. The pieces:
//!
//! ```ignore
//! // Turning it on: show `setup.qr` as an image, then check a first code.
//! let setup = TwoFactor::setup(user.id, &user.email).await?;
//! let recovery_codes = TwoFactor::confirm(user.id, &code).await?;
//!
//! // Logging in, after the password was right:
//! if TwoFactor::challenge(&session, &identity).await? {
//!     return Ok(Redirect::to("/two-factor"));
//! }
//! session.login(&identity)?;
//!
//! // The /two-factor form:
//! TwoFactor::login(&session, &code).await?;
//! ```
//!
//! Secrets are encrypted with `APP_KEY`, recovery codes are only kept as
//! hashes, every code works once, and five wrong codes lock the user's
//! two-factor check for five minutes.

use chyabrung_auth::{totp, Identity, Key, Session};
use chyabrung_core::{clock, Error, Result, ValidationErrors};
use chyabrung_db::{Db, QueryBuilder, Schema};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::fmt::Display;
use std::sync::OnceLock;

const TABLE: &str = "two_factor";
const PENDING: &str = "_two_factor";
const MAX_ATTEMPTS: i64 = 5;
const LOCK_MS: i64 = 5 * 60 * 1000;
/// How long after the password the code may be entered.
const PENDING_MS: i64 = 10 * 60 * 1000;
const RECOVERY_CODES: usize = 8;

/// Migration functions for the `two_factor` table. A migration file holds
/// just this line:
///
/// ```ignore
/// chyabrung::two_factor::tables!();
/// ```
pub use crate::__two_factor_tables as tables;

#[doc(hidden)]
#[macro_export]
macro_rules! __two_factor_tables {
    () => {
        pub fn up(schema: &mut $crate::db::Schema) {
            $crate::two_factor::create_tables(schema)
        }

        pub fn down(schema: &mut $crate::db::Schema) {
            $crate::two_factor::drop_tables(schema)
        }
    };
}

/// Create the `two_factor` table (used by [`tables!`]).
pub fn create_tables(schema: &mut Schema) {
    schema.create(TABLE, |table| {
        table.id();
        table.string("user_id").unique();
        table.text("secret");
        table.boolean("enabled").default(false);
        table.text("recovery_codes");
        table.big_integer("last_step").default(0);
        table.big_integer("attempts").default(0);
        table.big_integer("attempts_until").default(0);
    });
}

/// Drop the `two_factor` table (used by [`tables!`]).
pub fn drop_tables(schema: &mut Schema) {
    schema.drop_if_exists(TABLE);
}

/// What to show someone who is turning two-factor on.
#[derive(Debug, Clone, Serialize)]
pub struct TwoFactorSetup {
    /// The QR code to scan, for `<img src=...>`.
    pub qr: String,
    /// The secret, for typing into the app when scanning is not possible.
    pub secret: String,
    /// The `otpauth://` link that opens an authenticator app on a phone.
    pub url: String,
}

#[derive(Deserialize)]
struct Row {
    secret: String,
    enabled: bool,
    recovery_codes: String,
    last_step: i64,
}

#[derive(Serialize, Deserialize)]
struct Pending {
    identity: Identity,
    until: i64,
}

/// Two-factor authentication. See the [module docs](self).
#[derive(Debug, Clone, Copy)]
pub struct TwoFactor;

impl TwoFactor {
    /// Start turning two-factor on. `account` is the name shown in the
    /// authenticator app, usually the email. Nothing changes for the user
    /// until [`confirm`](Self::confirm); calling this again before that
    /// returns the same secret, so reloading the page is fine.
    pub async fn setup(user_id: impl Display, account: &str) -> Result<TwoFactorSetup> {
        let user = user_id.to_string();
        let encrypted = key()?.encrypt(&totp::secret(), &user)?;
        rows()?
            .insert_or_ignore(&[json!({ "user_id": user, "secret": encrypted, "enabled": false, "recovery_codes": "[]" })])
            .await?;
        let row = find(&user).await?.ok_or_else(|| Error::internal("Could not save the two-factor secret"))?;
        if row.enabled {
            return Err(Error::conflict("Two-factor authentication is already on."));
        }
        let secret = open(&row, &user)?;
        let app = chyabrung_core::config::env_value("APP_NAME").unwrap_or_else(|| "Chyabrung".into());
        let url = totp::url(&app, account, &secret);
        let svg = percent_encoding::utf8_percent_encode(&totp::qr_svg(&url)?, percent_encoding::NON_ALPHANUMERIC).to_string();
        Ok(TwoFactorSetup { qr: format!("data:image/svg+xml,{svg}"), secret, url })
    }

    /// Turn two-factor on after the user typed a first code from their app.
    /// Returns the recovery codes: show them once, they cannot be read again.
    pub async fn confirm(user_id: impl Display, code: &str) -> Result<Vec<String>> {
        let user = user_id.to_string();
        let row = find(&user).await?.ok_or_else(|| Error::conflict("Scan the QR code first."))?;
        if row.enabled {
            return Err(Error::conflict("Two-factor authentication is already on."));
        }
        verify(&user, &row, code).await?;
        let (codes, hashes) = new_codes(&user)?;
        rows()?.where_("user_id", user).update(&json!({ "enabled": true, "recovery_codes": hashes })).await?;
        Ok(codes)
    }

    /// Whether the user has two-factor on.
    pub async fn enabled(user_id: impl Display) -> Result<bool> {
        Ok(find(&user_id.to_string()).await?.is_some_and(|r| r.enabled))
    }

    /// Turn two-factor off. Needs a current code (or a recovery code), so a
    /// borrowed laptop is not enough.
    pub async fn disable(user_id: impl Display, code: &str) -> Result<()> {
        let user = user_id.to_string();
        Self::check(&user, Some(code)).await?;
        Self::reset(user).await
    }

    /// Turn two-factor off without a code: for an admin helping someone who
    /// lost both their phone and their recovery codes.
    pub async fn reset(user_id: impl Display) -> Result<()> {
        rows()?.where_("user_id", user_id.to_string()).delete().await?;
        Ok(())
    }

    /// Replace the recovery codes. Needs a current code. Returns the new ones.
    pub async fn new_recovery_codes(user_id: impl Display, code: &str) -> Result<Vec<String>> {
        let user = user_id.to_string();
        let row = find(&user).await?.filter(|r| r.enabled).ok_or_else(|| Error::conflict("Two-factor authentication is off."))?;
        verify(&user, &row, code).await?;
        let (codes, hashes) = new_codes(&user)?;
        rows()?.where_("user_id", user).update(&json!({ "recovery_codes": hashes })).await?;
        Ok(codes)
    }

    /// Call after the password was right and before `session.login`. Returns
    /// `true` when the user has two-factor on: they are **not** logged in
    /// yet, so send them to the page that asks for the code.
    pub async fn challenge(session: &Session, identity: &Identity) -> Result<bool> {
        if !Self::enabled(&identity.id).await? {
            return Ok(false);
        }
        session.logout();
        session.insert(PENDING, &Pending { identity: identity.clone(), until: clock::now_ms() + PENDING_MS })?;
        Ok(true)
    }

    /// Finish a login started by [`challenge`](Self::challenge): checks the
    /// code (or a recovery code) and logs the user in.
    pub async fn login(session: &Session, code: &str) -> Result<Identity> {
        let again = || Error::unauthorized("Please log in again.");
        let pending: Pending = session.get(PENDING).ok_or_else(again)?;
        if pending.until < clock::now_ms() {
            session.remove::<serde_json::Value>(PENDING);
            return Err(again());
        }
        let row = find(&pending.identity.id).await?.filter(|r| r.enabled).ok_or_else(again)?;
        verify(&pending.identity.id, &row, code).await?;
        session.remove::<serde_json::Value>(PENDING);
        session.login(&pending.identity)?;
        Ok(pending.identity)
    }

    /// For APIs that log in with one request: passes when two-factor is off
    /// or the code is right. Without a code the error is a `401` with the
    /// code `two_factor_required`, so the client knows to ask for it.
    pub async fn check(user_id: impl Display, code: Option<&str>) -> Result<()> {
        let user = user_id.to_string();
        let Some(row) = find(&user).await?.filter(|r| r.enabled) else { return Ok(()) };
        match code.filter(|c| !c.trim().is_empty()) {
            Some(code) => verify(&user, &row, code).await,
            None => Err(Error::unauthorized("Enter the code from your authenticator app.").with_code("two_factor_required")),
        }
    }
}

/// The key secrets are encrypted with. Kept for the whole run, because
/// without `APP_KEY` (development) every read would give a new random one.
fn key() -> Result<Key> {
    static KEY: OnceLock<Key> = OnceLock::new();
    if let Some(k) = KEY.get() {
        return Ok(k.clone());
    }
    let key = Key::from_env()?.derive("two-factor");
    Ok(KEY.get_or_init(|| key).clone())
}

fn rows() -> Result<QueryBuilder> {
    Ok(Db::current()?.table(TABLE))
}

async fn find(user: &str) -> Result<Option<Row>> {
    rows()?.where_("user_id", user).first().await
}

fn open(row: &Row, user: &str) -> Result<String> {
    key()?
        .decrypt(&row.secret, user)
        .ok_or_else(|| Error::internal("Cannot read the two-factor secret: was APP_KEY changed? `TwoFactor::reset(user_id)` lets the user start over"))
}

fn hash(user: &str, code: &str) -> Result<String> {
    let key = key()?;
    Ok(key.sign_bytes(format!("{user}/{code}").as_bytes()).iter().map(|b| format!("{b:02x}")).collect())
}

fn new_codes(user: &str) -> Result<(Vec<String>, String)> {
    let codes = totp::recovery_codes(RECOVERY_CODES);
    let hashes = codes.iter().map(|c| hash(user, &normal(c))).collect::<Result<Vec<_>>>()?;
    Ok((codes, serde_json::to_string(&hashes)?))
}

/// People type codes with spaces, dashes and capitals.
fn normal(code: &str) -> String {
    code.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase()
}

/// Accept an app code or a recovery code, each of them once.
async fn verify(user: &str, row: &Row, code: &str) -> Result<()> {
    count_attempt(user).await?;
    let code = normal(code);
    let mine = || Ok::<_, Error>(rows()?.where_("user_id", user));

    // The conditions in both updates make sure that of two requests with
    // the same code only one gets through.
    let accepted = if let Some(step) = totp::verify(&open(row, user)?, &code, row.last_step)? {
        mine()?.where_op("last_step", "<", step).update(&json!({ "last_step": step })).await? == 1
    } else {
        let mut hashes: Vec<String> = serde_json::from_str(&row.recovery_codes)?;
        let before = hashes.len();
        let used = hash(user, &code)?;
        hashes.retain(|h| *h != used);
        hashes.len() < before
            && mine()?
                .where_("recovery_codes", row.recovery_codes.as_str())
                .update(&json!({ "recovery_codes": serde_json::to_string(&hashes)? }))
                .await?
                == 1
    };
    if !accepted {
        let mut errors = ValidationErrors::new();
        errors.add("code", "This code is not right. Check your authenticator app and try again.");
        return Err(errors.into());
    }
    mine()?.update(&json!({ "attempts": 0, "attempts_until": 0 })).await?;
    Ok(())
}

/// Count this try before checking the code, so parallel guesses count too.
async fn count_attempt(user: &str) -> Result<()> {
    let now = clock::now_ms();
    let mine = || Ok::<_, Error>(rows()?.where_("user_id", user));
    let first = mine()?.where_op("attempts_until", "<=", now).update(&json!({ "attempts": 1, "attempts_until": now + LOCK_MS })).await?;
    if first == 1 {
        return Ok(());
    }
    let next = mine()?.where_op("attempts_until", ">", now).where_op("attempts", "<", MAX_ATTEMPTS).increment("attempts", 1).await?;
    if next == 1 {
        return Ok(());
    }
    Err(Error::too_many_requests("Too many wrong codes. Try again in five minutes."))
}
