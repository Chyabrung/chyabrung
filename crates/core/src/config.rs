//! Configuration from `.env` files, environment variables and `chyabrung.toml`.
//!
//! Lookup order for `config.get("app.port")`:
//! 1. the environment variable `APP_PORT` (dots become underscores, upper-cased),
//! 2. `[environments.<env>]` overrides in `chyabrung.toml`,
//! 3. the base value in `chyabrung.toml`.
//!
//! The environment is read from `APP_ENV` (or `CHY_ENV`) and defaults to
//! `development` in debug builds and `production` in release builds. `.env` is loaded first, then `.env.<env>` (which wins).
//! String values may reference environment variables as `${VAR}` or
//! `${VAR:-default}`.
//!
//! ```toml
//! [app]
//! name = "blog"
//! port = 2007
//!
//! [database]
//! url = "${DATABASE_URL:-postgres://postgres@127.0.0.1/blog}"
//!
//! [environments.production.app]
//! port = 8080
//! ```

use crate::error::{Error, Result};
use serde::de::DeserializeOwned;
use std::fmt;
use std::path::Path;
use std::sync::{Once, OnceLock};

/// The runtime environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Environment {
    /// Local development: verbose errors, dev error pages.
    Development,
    /// Automated tests.
    Testing,
    /// Production: redacted errors, JSON logs.
    Production,
    /// Any other named environment (e.g. `staging`).
    Custom(String),
}

impl Environment {
    /// Parse from a string (`dev`, `development`, `test`, `prod`, ...).
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "" | "dev" | "development" | "local" => Environment::Development,
            "test" | "testing" => Environment::Testing,
            "prod" | "production" => Environment::Production,
            other => Environment::Custom(other.to_string()),
        }
    }
    /// The canonical name.
    pub fn name(&self) -> &str {
        match self {
            Environment::Development => "development",
            Environment::Testing => "testing",
            Environment::Production => "production",
            Environment::Custom(s) => s,
        }
    }
}

impl fmt::Display for Environment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

static ENV: OnceLock<Environment> = OnceLock::new();

/// The current environment (cached after first call).
///
/// Without `APP_ENV`/`CHY_ENV`, debug builds (`cargo run`, `chy dev`) run as
/// `development` and release builds as `production`, so a server started
/// without settings never shows development error pages.
pub fn environment() -> &'static Environment {
    ENV.get_or_init(|| {
        load_dotenv();
        match std::env::var("APP_ENV").or_else(|_| std::env::var("CHY_ENV")) {
            Ok(v) => Environment::parse(&v),
            Err(_) if cfg!(debug_assertions) => Environment::Development,
            Err(_) => Environment::Production,
        }
    })
}

/// Whether we are in development or testing (enables detailed error output).
pub fn is_dev() -> bool {
    is_local()
}

/// Whether the app runs on a developer's machine (`development` or
/// `testing`). Every other environment, including `staging`, gets the
/// production security defaults: `Secure` cookies and a required `APP_KEY`.
pub fn is_local() -> bool {
    matches!(environment(), Environment::Development | Environment::Testing)
}

/// Whether we are in production.
pub fn is_production() -> bool {
    matches!(environment(), Environment::Production)
}

/// Load `.env` and `.env.<APP_ENV>` once. Existing environment variables win.
pub fn load_dotenv() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let env = std::env::var("APP_ENV").or_else(|_| std::env::var("CHY_ENV")).ok();
        if let Some(env) = env.or_else(|| dotenv_value("APP_ENV")) {
            let _ = dotenvy::from_filename(format!(".env.{}", Environment::parse(&env).name()));
            let _ = dotenvy::from_filename(format!(".env.{env}"));
        }
        let _ = dotenvy::dotenv();
    });
}

fn dotenv_value(key: &str) -> Option<String> {
    dotenvy::from_filename_iter(".env")
        .ok()?
        .flatten()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v)
}

/// Loaded configuration. Cheap to clone; register it as app state to use
/// `State<Config>` in handlers.
#[derive(Debug, Clone)]
pub struct Config {
    env: Environment,
    table: toml::Table,
}

impl Default for Config {
    fn default() -> Self {
        Self { env: environment().clone(), table: toml::Table::new() }
    }
}

impl Config {
    /// Load `.env` files and `chyabrung.toml` (or the file in `CHY_CONFIG`).
    /// A missing config file is not an error.
    pub fn load() -> Result<Self> {
        load_dotenv();
        let path = std::env::var("CHY_CONFIG").unwrap_or_else(|_| "chyabrung.toml".into());
        Self::load_from(path)
    }

    /// Load from a specific file path.
    pub fn load_from(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        if !path.exists() {
            return Ok(Self::default());
        }
        let s = std::fs::read_to_string(path)
            .map_err(|e| Error::internal(format!("Failed to read {}: {e}", path.display())))?;
        Self::from_toml_str(&s, environment().clone())
            .map_err(|e| Error::internal(format!("{}: {}", path.display(), e.message())))
    }

    /// Parse TOML for a specific environment.
    pub fn from_toml_str(s: &str, env: Environment) -> Result<Self> {
        let mut table: toml::Table =
            s.parse().map_err(|e| Error::internal(format!("Invalid TOML configuration: {e}")))?;
        let envs = table.remove("environments");
        if let Some(toml::Value::Table(mut envs)) = envs {
            if let Some(toml::Value::Table(over)) = envs.remove(env.name()) {
                merge(&mut table, over);
            }
        }
        interpolate_table(&mut table);
        Ok(Self { env, table })
    }

    /// The environment this config was loaded for.
    pub fn env(&self) -> &Environment {
        &self.env
    }

    /// Get a value by dotted key (`"app.port"`), honoring env var overrides.
    pub fn get<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        let env_key = key.replace(['.', '-'], "_").to_ascii_uppercase();
        if let Ok(raw) = std::env::var(&env_key) {
            if let Some(v) = parse_env_value::<T>(&raw) {
                return Some(v);
            }
        }
        let value = self.lookup(key)?;
        value.clone().try_into().ok()
    }

    /// Get a value or a default.
    pub fn get_or<T: DeserializeOwned>(&self, key: &str, default: T) -> T {
        self.get(key).unwrap_or(default)
    }

    /// Get a required value with a helpful error.
    pub fn require<T: DeserializeOwned>(&self, key: &str) -> Result<T> {
        self.get(key).ok_or_else(|| {
            let env_key = key.replace(['.', '-'], "_").to_ascii_uppercase();
            let (section, field) = key.rsplit_once('.').unwrap_or(("", key));
            Error::internal(format!(
                "Missing configuration `{key}`: set {env_key} in your environment/.env, or `{field} = ...` under [{section}] in chyabrung.toml"
            ))
        })
    }

    /// Deserialize a whole section into a struct.
    pub fn section<T: DeserializeOwned>(&self, key: &str) -> Result<T> {
        let v = self
            .lookup(key)
            .cloned()
            .unwrap_or_else(|| toml::Value::Table(toml::Table::new()));
        v.try_into()
            .map_err(|e| Error::internal(format!("Invalid configuration section [{key}]: {e}")))
    }

    /// Set a value (useful in tests).
    pub fn set(&mut self, key: &str, value: impl Into<toml::Value>) {
        let mut cur = &mut self.table;
        let parts: Vec<&str> = key.split('.').collect();
        for (i, p) in parts.iter().enumerate() {
            if i == parts.len() - 1 {
                cur.insert((*p).to_string(), value.into());
                return;
            }
            let entry = cur
                .entry((*p).to_string())
                .or_insert_with(|| toml::Value::Table(toml::Table::new()));
            if !entry.is_table() {
                *entry = toml::Value::Table(toml::Table::new());
            }
            match entry {
                toml::Value::Table(t) => cur = t,
                _ => return,
            }
        }
    }

    fn lookup(&self, key: &str) -> Option<&toml::Value> {
        let mut parts = key.split('.');
        let first = parts.next()?;
        let mut cur = self.table.get(first)?;
        for p in parts {
            cur = cur.as_table()?.get(p)?;
        }
        Some(cur)
    }
}

fn parse_env_value<T: DeserializeOwned>(raw: &str) -> Option<T> {
    if let Ok(t) = format!("v = {raw}").parse::<toml::Table>() {
        if let Some(v) = t.get("v") {
            if let Ok(out) = v.clone().try_into::<T>() {
                return Some(out);
            }
        }
    }
    toml::Value::String(raw.to_string()).try_into::<T>().ok()
}

fn merge(base: &mut toml::Table, over: toml::Table) {
    for (k, v) in over {
        match (base.get_mut(&k), v) {
            (Some(toml::Value::Table(b)), toml::Value::Table(o)) => merge(b, o),
            (_, v) => {
                base.insert(k, v);
            }
        }
    }
}

fn interpolate_table(t: &mut toml::Table) {
    for (_, v) in t.iter_mut() {
        interpolate_value(v);
    }
}

fn interpolate_value(v: &mut toml::Value) {
    match v {
        toml::Value::String(s) => *s = interpolate(s),
        toml::Value::Table(t) => interpolate_table(t),
        toml::Value::Array(a) => a.iter_mut().for_each(interpolate_value),
        _ => {}
    }
}

/// Expand `${VAR}` and `${VAR:-default}` in a string.
pub fn interpolate(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find('}') {
            Some(end) => {
                let expr = &after[..end];
                let (name, default) = match expr.split_once(":-") {
                    Some((n, d)) => (n, Some(d)),
                    None => (expr, None),
                };
                let val = std::env::var(name.trim()).ok().filter(|v| !v.is_empty());
                out.push_str(&val.or(default.map(str::to_owned)).unwrap_or_default());
                rest = &after[end + 1..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOML: &str = r#"
        [app]
        name = "demo"
        port = 3000
        [database]
        url = "${CHY_TEST_UNSET_VAR:-sqlite::memory:}"
        [environments.production.app]
        port = 8080
    "#;

    #[test]
    fn env_overrides() {
        let dev = Config::from_toml_str(TOML, Environment::Development).unwrap();
        assert_eq!(dev.get::<u16>("app.port"), Some(3000));
        let prod = Config::from_toml_str(TOML, Environment::Production).unwrap();
        assert_eq!(prod.get::<u16>("app.port"), Some(8080));
        assert_eq!(prod.get::<String>("app.name").as_deref(), Some("demo"));
    }

    #[test]
    fn interpolation_default() {
        let c = Config::from_toml_str(TOML, Environment::Development).unwrap();
        assert_eq!(c.get::<String>("database.url").as_deref(), Some("sqlite::memory:"));
    }

    #[test]
    fn env_var_wins() {
        std::env::set_var("CHYTEST_SECTION_VALUE", "42");
        let c = Config::from_toml_str("[chytest_section]\nvalue = 1", Environment::Development).unwrap();
        assert_eq!(c.get::<i64>("chytest_section.value"), Some(42));
    }

    #[test]
    fn require_has_helpful_error() {
        let c = Config::default();
        let e = c.require::<String>("mail.smtp_host_xyz").unwrap_err();
        assert!(e.message().contains("MAIL_SMTP_HOST_XYZ"));
    }

    #[test]
    fn set_and_section() {
        #[derive(serde::Deserialize)]
        struct Mail {
            host: String,
        }
        let mut c = Config::default();
        c.set("mailx.host", "smtp.local");
        let m: Mail = c.section("mailx").unwrap();
        assert_eq!(m.host, "smtp.local");
    }

    #[test]
    fn env_parse() {
        assert_eq!(Environment::parse("prod"), Environment::Production);
        assert_eq!(Environment::parse("staging"), Environment::Custom("staging".into()));
    }
}

/// A setting from the environment, treating empty values and the word
/// `null` (common in `.env` files) as unset.
pub fn env_value(key: &str) -> Option<String> {
    std::env::var(key).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty() && !v.eq_ignore_ascii_case("null"))
}

/// The database when `DB_CONNECTION` is not set: PostgreSQL.
pub const DEFAULT_CONNECTION: &str = "pgsql";

/// The default SQLite file when `DB_CONNECTION=sqlite` has no `DB_DATABASE`.
pub const DEFAULT_SQLITE_PATH: &str = "database/database.sqlite";

/// The database URL, from (first match wins):
///
/// 1. `DATABASE_URL`, e.g. `postgres://user:pass@host/db` (Docker, hosting providers);
/// 2. `DB_CONNECTION` (`pgsql`/`postgres`, `mysql`/`mariadb`, `sqlite`) with
///    `DB_HOST`, `DB_PORT`, `DB_DATABASE`, `DB_USERNAME`, `DB_PASSWORD`.
///    Without `DB_CONNECTION` it is PostgreSQL.
///
/// Loads `.env` first.
pub fn database_url() -> std::result::Result<String, String> {
    load_dotenv();
    if let Some(url) = env_value("DATABASE_URL") {
        return Ok(url);
    }
    let connection = env_value("DB_CONNECTION").unwrap_or_else(|| DEFAULT_CONNECTION.into());
    database_url_from_parts(&connection, &env_value)
}

/// Build a URL from `DB_*` style parts (`get` looks a key up).
pub fn database_url_from_parts(connection: &str, get: &dyn Fn(&str) -> Option<String>) -> std::result::Result<String, String> {
    use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
    let enc = |s: &str| utf8_percent_encode(s, NON_ALPHANUMERIC).to_string();
    let (scheme, default_port) = match connection.trim().to_ascii_lowercase().as_str() {
        "sqlite" | "sqlite3" => {
            let path = get("DB_DATABASE").unwrap_or_else(|| DEFAULT_SQLITE_PATH.to_string());
            return Ok(if path == ":memory:" { "sqlite::memory:".into() } else { format!("sqlite://{}", path.replace('\\', "/")) });
        }
        "pgsql" | "postgres" | "postgresql" | "pg" => ("postgres", 5432),
        "mysql" | "mariadb" => ("mysql", 3306),
        other => return Err(format!("unknown DB_CONNECTION `{other}`: use pgsql, mysql or sqlite")),
    };
    let database = get("DB_DATABASE").ok_or_else(|| format!("no database is set: add DB_DATABASE (the name of the {connection} database) or DATABASE_URL to .env"))?;
    let host = get("DB_HOST").unwrap_or_else(|| "127.0.0.1".into());
    let port = get("DB_PORT").and_then(|p| p.parse::<u16>().ok()).unwrap_or(default_port);
    let auth = match (get("DB_USERNAME"), get("DB_PASSWORD")) {
        (Some(u), Some(p)) => format!("{}:{}@", enc(&u), enc(&p)),
        (Some(u), None) => format!("{}@", enc(&u)),
        _ => String::new(),
    };
    let host = if host.contains(':') && !host.starts_with('[') { format!("[{host}]") } else { host };
    Ok(format!("{scheme}://{auth}{host}:{port}/{}", enc(&database)))
}

#[cfg(test)]
mod database_url_tests {
    use super::database_url_from_parts;
    use std::collections::HashMap;

    fn url(conn: &str, vars: &[(&str, &str)]) -> Result<String, String> {
        let m: HashMap<String, String> = vars.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        database_url_from_parts(conn, &|k| m.get(k).cloned())
    }

    #[test]
    fn builds_urls() {
        assert_eq!(url("sqlite", &[]).unwrap(), "sqlite://database/database.sqlite");
        assert_eq!(url("sqlite", &[("DB_DATABASE", "data\\app.db")]).unwrap(), "sqlite://data/app.db");
        assert_eq!(
            url("mysql", &[("DB_DATABASE", "shop"), ("DB_USERNAME", "root"), ("DB_PASSWORD", "p@ss:w/rd")]).unwrap(),
            "mysql://root:p%40ss%3Aw%2Frd@127.0.0.1:3306/shop"
        );
        assert_eq!(
            url("pgsql", &[("DB_DATABASE", "app"), ("DB_HOST", "db"), ("DB_PORT", "6543"), ("DB_USERNAME", "u")]).unwrap(),
            "postgres://u@db:6543/app"
        );
        assert!(url("mysql", &[]).unwrap_err().contains("DB_DATABASE"));
        assert!(url("oracle", &[]).is_err());
    }
}
