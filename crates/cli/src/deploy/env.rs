//! The production settings (`.env.production`): created on the first deploy
//! and checked before every deploy.

use crate::doctor::{check_app_key, Level};
use crate::util::CliResult;
use super::config::Target;

/// Set by each target itself; values from the file would break it.
const SET_BY_TARGET: &[&str] = &["APP_ENV", "CHY_ENV", "APP_HOST", "APP_PORT", "APP_RELEASE", "TRUST_PROXY"];

/// Parsed `KEY=value` settings.
#[derive(Debug, Clone, Default)]
pub struct Env {
    pub vars: Vec<(String, String)>,
}

impl Env {
    pub fn parse(file: &str, content: &str) -> CliResult<Self> {
        let vars = dotenvy::from_read_iter(content.as_bytes())
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("{file}: {e}"))?;
        Ok(Self { vars })
    }

    /// The settings the app reads when it is started here with `start`:
    /// `.env`, then `.env.<environment>`, then the variables of the system.
    pub fn for_development(start: &[(std::ffi::OsString, std::ffi::OsString)]) -> Self {
        let read = |file: &str| std::fs::read_to_string(file).ok().and_then(|text| Self::parse(file, &text).ok()).unwrap_or_default().vars;
        let system: Vec<(String, String)> =
            start.iter().filter_map(|(k, v)| Some((k.to_str()?.to_string(), v.to_str()?.to_string()))).collect();
        let mut env = Self { vars: read(".env") };
        let name = Self { vars: [env.vars.clone(), system.clone()].concat() }.get("APP_ENV").unwrap_or_default();
        env.vars.extend(read(&format!(".env.{}", chyabrung_core::config::Environment::parse(&name).name())));
        env.vars.extend(system);
        env
    }

    /// A setting; empty and `null` count as unset.
    pub fn get(&self, key: &str) -> Option<String> {
        let v = self.vars.iter().rev().find(|(k, _)| k == key)?.1.trim();
        (!v.is_empty() && !v.eq_ignore_ascii_case("null")).then(|| v.to_string())
    }

    /// The settings to hand to a container platform, without unset ones.
    pub fn for_platform(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        for (k, _) in &self.vars {
            if SET_BY_TARGET.contains(&k.as_str()) || out.iter().any(|(o, _)| o == k) {
                continue;
            }
            if let Some(v) = self.get(k) {
                out.push((k.clone(), v));
            }
        }
        out
    }

    /// The database URL, found the same way the app finds it.
    pub fn database_url(&self) -> CliResult<String> {
        if let Some(url) = self.get("DATABASE_URL") {
            return Ok(url);
        }
        let connection = self.get("DB_CONNECTION").unwrap_or_else(|| chyabrung_core::config::DEFAULT_CONNECTION.into());
        chyabrung_core::config::database_url_from_parts(&connection, &|k| self.get(k))
    }

    /// Whether `docker-compose.yml` brings the database: no other one is set,
    /// or only the PostgreSQL server of the developer's computer.
    pub fn uses_compose_database(&self, features: &[String]) -> bool {
        if self.get("DATABASE_URL").is_some() {
            return false;
        }
        let Some(connection) = self.get("DB_CONNECTION") else { return true };
        if connection.starts_with("sqlite") {
            return true;
        }
        let local = self.get("DB_HOST").is_none_or(|h| h == "localhost" || h == "::1" || h.starts_with("127."));
        local && ["pgsql", "postgres", "postgresql", "pg"].contains(&connection.as_str()) && features.iter().any(|f| f == "postgres")
    }
}

/// A new `.env.production` from `.env.example`: production mode, a new
/// `APP_KEY`, and no host or port.
pub fn create(example: &str, app: &str, postgres_password: bool) -> String {
    let mut out: Vec<String> = Vec::new();
    for line in example.lines() {
        let key = line.split('=').next().unwrap_or_default().trim();
        match key {
            "APP_KEY" => {}
            _ if SET_BY_TARGET.contains(&key) => {}
            _ => out.push(line.trim_end().to_string()),
        }
    }
    if !out.iter().any(|l| l.starts_with("APP_NAME=")) {
        out.insert(0, format!("APP_NAME=\"{app}\""));
    }
    out.insert(1, "APP_ENV=production".into());
    out.insert(2, format!("APP_KEY={}", crate::util::new_key()));
    if postgres_password {
        use rand::RngCore;
        let mut b = [0u8; 24];
        rand::thread_rng().fill_bytes(&mut b);
        out.push(format!("POSTGRES_PASSWORD={}", b.iter().map(|b| format!("{b:02x}")).collect::<String>()));
    }
    out.join("\n") + "\n"
}

/// `.gitignore` with `file` added, or `None` when it is already ignored.
pub fn gitignore_with(current: &str, file: &str) -> Option<String> {
    let ignored = current.lines().map(|l| l.trim().trim_start_matches('/')).any(|l| l == file || l == ".env*" || l == ".env.*");
    (!ignored).then(|| {
        let sep = if current.is_empty() || current.ends_with('\n') { "" } else { "\n" };
        format!("{current}{sep}{file}\n")
    })
}

/// Everything that would stop the app from working on `target` (`Fail`), or
/// that is probably a mistake (`Warn`).
pub fn check(env: &Env, target: Target, features: &[String], example: &Env) -> Vec<(Level, String)> {
    let mut out = Vec::new();
    let mut fail = |s: String| out.push((Level::Fail, s));
    let on = |f: &str| features.iter().any(|x| x == f);

    for key in ["APP_ENV", "CHY_ENV"] {
        if let Some(v) = env.get(key).filter(|v| !v.eq_ignore_ascii_case("production")) {
            fail(format!("{key}={v}: a deployed app must use {key}=production (or remove the line)"));
        }
    }
    if on("auth") || env.get("APP_KEY").is_some() {
        let (level, detail) = check_app_key(env.get("APP_KEY").as_deref(), true);
        if level == Level::Fail {
            fail(format!("APP_KEY: {}", detail.replace("chy key:generate", "chy key:generate --show")));
        }
    }

    if ["sqlite", "postgres", "mysql"].iter().any(|d| on(d)) {
        // The compose file brings its own database when none is set.
        if !(target == Target::Docker && env.uses_compose_database(features)) {
            match env.database_url() {
                Err(e) => fail(e),
                Ok(url) => database(&url, target, &on, &mut fail),
            }
        }
    }

    let mut warn = |s: &str| out.push((Level::Warn, s.to_string()));
    if on("mail") && env.get("MAIL_MAILER").is_none_or(|m| m == "log") {
        warn("MAIL_MAILER=log: emails are written to the log, not sent");
    }
    if target.loses_files() {
        if on("storage") && env.get("FILESYSTEM_DISK").is_none_or(|d| d == "local") {
            warn("FILESYSTEM_DISK=local: uploaded files are lost on every deploy; use s3");
        }
        if env.get("CACHE_STORE").is_some_and(|c| c == "file") {
            warn("CACHE_STORE=file: every instance has its own cache; use database or redis");
        }
    }
    let missing: Vec<&str> = example
        .vars
        .iter()
        .map(|(k, _)| k.as_str())
        .filter(|k| !SET_BY_TARGET.contains(k) && !env.vars.iter().any(|(e, _)| e == k))
        .collect();
    if !missing.is_empty() {
        warn(&format!("in .env.example but not here: {}", missing.join(", ")));
    }
    out
}

fn database(url: &str, target: Target, on: &dyn Fn(&str) -> bool, fail: &mut dyn FnMut(String)) {
    let scheme = url.split(':').next().unwrap_or_default();
    let feature = match scheme {
        "postgres" | "postgresql" => "postgres",
        "mysql" | "mariadb" => "mysql",
        _ => "sqlite",
    };
    if !on(feature) {
        fail(format!("the database is {scheme}, but the app is built without it: run `chy add {feature}`"));
    }
    if feature == "sqlite" {
        let path = url.trim_start_matches("sqlite:").trim_start_matches("//");
        match target {
            Target::Aws | Target::Cloudflare => fail(format!(
                "SQLite is a file, and {} wipes the disk on every deploy: set DATABASE_URL to a PostgreSQL or MySQL database",
                target.name()
            )),
            Target::Vps if !["database/", "storage/", "/"].iter().any(|p| path.starts_with(p)) => {
                fail(format!("the SQLite file `{path}` would be lost on the next deploy: put it in database/ or storage/"));
            }
            _ => {}
        }
        return;
    }
    let host = url.split("://").nth(1).unwrap_or_default().split('/').next().unwrap_or_default().rsplit('@').next().unwrap_or_default();
    let local = host.starts_with("127.") || host.starts_with("[::1]") || host == "localhost" || host.starts_with("localhost:");
    if local && target != Target::Vps {
        fail(format!("the database host `{host}` means the container itself: use the address of the database server"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn problems(env: &str, target: Target, features: &[&str]) -> Vec<(Level, String)> {
        let features: Vec<String> = features.iter().map(|s| s.to_string()).collect();
        check(&Env::parse("x", env).unwrap(), target, &features, &Env::default())
    }

    fn fails(env: &str, target: Target, features: &[&str]) -> String {
        problems(env, target, features).into_iter().filter(|p| p.0 == Level::Fail).map(|p| p.1).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn created_settings_are_valid() {
        let example = "APP_NAME=\"shop\"\nAPP_ENV=development\nAPP_KEY=\nAPP_HOST=127.0.0.1\nAPP_PORT=2007\n\nDB_CONNECTION=pgsql\nDB_HOST=127.0.0.1\nDB_DATABASE=shop\nDB_USERNAME=postgres\nMAIL_FROM_NAME=\"${APP_NAME}\"\n";
        let made = create(example, "shop", true);
        assert!(!made.contains("APP_PORT") && !made.contains("development") && made.contains("POSTGRES_PASSWORD="), "{made}");
        for t in [Target::Docker, Target::Vps] {
            assert_eq!(fails(&made, t, &["auth", "postgres"]), "");
        }
        assert!(fails(&made, Target::Aws, &["auth", "postgres"]).contains("127.0.0.1"));
        let env = Env::parse("x", &made).unwrap();
        assert_eq!(env.get("MAIL_FROM_NAME").as_deref(), Some("shop"));
        assert_eq!(fails(&create("", "shop", false), Target::Vps, &["auth"]), "");
    }

    #[test]
    fn must_be_production_with_a_key() {
        assert!(fails("APP_ENV=development", Target::Vps, &[]).contains("APP_ENV=production"));
        assert!(fails("export CHY_ENV=\"local\"", Target::Vps, &[]).contains("CHY_ENV"));
        assert!(fails("", Target::Vps, &["auth"]).contains("APP_KEY"));
        assert!(fails("APP_KEY=short", Target::Vps, &[]).contains("APP_KEY"));
        assert_eq!(fails("", Target::Vps, &[]), "");
    }

    #[test]
    fn database_must_fit_the_target() {
        let pg = "DATABASE_URL=postgres://u:p@db.example.com:5432/shop";
        assert_eq!(fails(pg, Target::Aws, &["postgres"]), "");
        assert!(fails(pg, Target::Aws, &["sqlite"]).contains("chy add postgres"));
        let local = "DB_CONNECTION=pgsql\nDB_DATABASE=shop\nDB_USERNAME=u\nDB_PASSWORD=p";
        assert_eq!(fails(local, Target::Docker, &["postgres"]), "", "the compose file brings PostgreSQL");
        assert!(fails(local, Target::Aws, &["postgres"]).contains("127.0.0.1"));
        let mysql = "DB_CONNECTION=mysql\nDB_DATABASE=shop";
        assert!(fails(mysql, Target::Docker, &["mysql"]).contains("127.0.0.1"));
        let remote = Env::parse("x", "DB_CONNECTION=pgsql\nDB_HOST=db.example.com\nDB_DATABASE=shop").unwrap();
        assert!(!remote.uses_compose_database(&["postgres".to_string()]));
        assert!(fails("", Target::Vps, &["postgres"]).contains("DB_DATABASE"));
        assert_eq!(fails(local, Target::Vps, &["postgres"]), "");
        assert!(fails("DATABASE_URL=sqlite://app.db", Target::Vps, &["sqlite"]).contains("app.db"));
        assert_eq!(fails("DATABASE_URL=sqlite://storage/app.db", Target::Vps, &["sqlite"]), "");
    }

    #[test]
    fn warns_about_likely_mistakes() {
        let example = Env::parse("x", "STRIPE_KEY=\nAPP_PORT=1").unwrap();
        let features = vec!["mail".to_string(), "storage".to_string()];
        let w = check(&Env::default(), Target::Aws, &features, &example);
        assert!(w.iter().all(|p| p.0 == Level::Warn));
        let text = format!("{w:?}");
        assert!(text.contains("STRIPE_KEY") && text.contains("MAIL_MAILER") && text.contains("FILESYSTEM_DISK") && !text.contains("APP_PORT"));
    }

    #[test]
    fn platform_settings() {
        let env = Env::parse("x", "APP_PORT=1\nA=1\nA=2\nB=\nC=null\nD=\"x y\"").unwrap();
        assert_eq!(env.for_platform(), [("A".to_string(), "2".to_string()), ("D".into(), "x y".into())]);
    }

    #[test]
    fn ignored_by_git() {
        assert_eq!(gitignore_with("/target\n.env", ".env.production").as_deref(), Some("/target\n.env\n.env.production\n"));
        assert_eq!(gitignore_with(".env.production\n", ".env.production"), None);
        assert_eq!(gitignore_with(".env.*\n", ".env.production"), None);
    }
}
