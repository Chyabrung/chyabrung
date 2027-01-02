//! The devices a user is logged in on, and how to log one out.
//!
//! ```ignore
//! session.devices().await?;            // "Chrome on Windows", last active, ...
//! session.logout_device(&id).await?;   // ends that one
//! ```

use crate::session::Data;
use chyabrung_core::time::Timestamp;
use serde::Serialize;
use sha2::{Digest, Sha256};

/// Where the device lives in the session.
pub(crate) const DEVICE_KEY: &str = "_device";

/// The longest name of an app that is shown, in characters.
const LONGEST_NAME: usize = 40;

/// A device a user is logged in on. See [`Session::devices`](crate::Session::devices).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Device {
    /// The id, for [`Session::logout_device`](crate::Session::logout_device).
    /// Nobody can log in with it.
    pub id: String,
    /// What it is, like `Chrome on Windows`.
    pub name: String,
    /// The address it logged in from.
    pub ip: Option<String>,
    /// When it logged in.
    pub logged_in_at: Timestamp,
    /// When it was last used, to the minute. For an app with a refresh
    /// token: when it last got a new one.
    pub last_active_at: Timestamp,
    /// Whether this is the device that asks.
    pub current: bool,
}

impl Device {
    /// The device of a session, for your own [`SessionStore`](crate::SessionStore).
    /// `last_active_at` is in seconds since 1970.
    pub fn of_session(session_id: &str, data: &Data, last_active_at: i64) -> Self {
        Self::with_id(hash(session_id), data, last_active_at)
    }

    pub(crate) fn with_id(id: String, data: &Data, last_active_at: i64) -> Self {
        let device = data.get(DEVICE_KEY);
        let text = |key: &str| device.and_then(|d| d.get(key)).and_then(|v| v.as_str()).map(str::to_owned);
        let at = device.and_then(|d| d.get("at")).and_then(|v| v.as_i64()).unwrap_or(last_active_at);
        let time = |seconds| Timestamp::from_second(seconds).unwrap_or_else(|_| chyabrung_core::now().timestamp());
        Self {
            id,
            name: text("name").unwrap_or_else(|| describe(None)),
            ip: text("ip"),
            logged_in_at: time(at),
            last_active_at: time(last_active_at),
            current: false,
        }
    }
}

/// What is kept about the device of a request when somebody logs in.
pub(crate) fn seen(user_agent: Option<&str>, ip: Option<String>, now: u64) -> serde_json::Value {
    serde_json::json!({ "name": describe(user_agent), "ip": ip, "at": now })
}

/// An id is random and long, so a plain hash cannot be guessed back.
pub(crate) fn hash(id: &str) -> String {
    Sha256::digest(id.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// A `User-Agent` header in words: `Firefox on Linux`.
fn describe(user_agent: Option<&str>) -> String {
    let Some(ua) = user_agent.map(str::trim).filter(|ua| !ua.is_empty()) else { return "Unknown device".into() };
    let find = |known: &[(&str, &'static str)]| known.iter().find(|(part, _)| ua.contains(part)).map(|(_, name)| *name);
    // The order matters: Edge also says Chrome, and Chrome also says Safari.
    let browser = find(&[
        ("Edg", "Edge"),
        ("OPR/", "Opera"),
        ("SamsungBrowser/", "Samsung Internet"),
        ("Firefox/", "Firefox"),
        ("FxiOS/", "Firefox"),
        ("Chrome/", "Chrome"),
        ("CriOS/", "Chrome"),
        ("Safari/", "Safari"),
    ]);
    // Android also says Linux, and an iPhone also says Mac OS X.
    let system = find(&[
        ("iPhone", "iPhone"),
        ("iPad", "iPad"),
        ("Android", "Android"),
        ("CrOS", "ChromeOS"),
        ("Windows", "Windows"),
        ("Mac OS X", "Mac"),
        ("Macintosh", "Mac"),
        ("Linux", "Linux"),
    ]);
    let app = match browser {
        Some(browser) => browser.to_string(),
        None if ua.starts_with("Mozilla/") => "Unknown browser".into(),
        // An app names itself first: `MyShop/2.1 (iPhone; iOS 18.0)`.
        None => ua.split(['/', '(']).next().unwrap_or(ua).trim().chars().filter(|c| !c.is_control()).take(LONGEST_NAME).collect(),
    };
    match system {
        Some(system) if app.is_empty() => system.to_string(),
        Some(system) => format!("{app} on {system}"),
        None if app.is_empty() => "Unknown device".into(),
        None => app,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_devices() {
        let windows = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Safari/537.36";
        for (ua, name) in [
            (windows, "Chrome on Windows"),
            (&format!("{windows} Edg/130.0.0.0"), "Edge on Windows"),
            ("Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1", "Safari on iPhone"),
            ("Mozilla/5.0 (X11; Linux x86_64; rv:130.0) Gecko/20100101 Firefox/130.0", "Firefox on Linux"),
            ("Mozilla/5.0 (Linux; Android 15) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Mobile Safari/537.36", "Chrome on Android"),
            ("MyShop/2.1 (iPhone; iOS 18.0)", "MyShop on iPhone"),
            ("okhttp/4.12.0", "okhttp"),
            ("Mozilla/5.0", "Unknown browser"),
            ("  ", "Unknown device"),
        ] {
            assert_eq!(describe(Some(ua)), name, "{ua}");
        }
        assert_eq!(describe(None), "Unknown device");
        assert_eq!(describe(Some(&"x".repeat(5000))).len(), LONGEST_NAME);
    }
}
