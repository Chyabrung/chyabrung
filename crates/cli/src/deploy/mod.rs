//! `chy deploy`: build the app for production, check its settings, migrate
//! the database, start the new version and send visitors to it once it is
//! healthy. `chy deploy:rollback` goes back.
//!
//! Every target works the same way: a deploy is a *release*, named after its
//! time (`20261229101500`). A release that fails never replaces the live one.

mod aws;
mod cloudflare;
pub mod config;
mod docker;
pub mod env;
mod shell;
mod vps;

use crate::doctor::Level;
use crate::util::{ok, step, CliResult};
use config::{Deploy, Target};
use env::Env;
use shell::{Cmd, Shell};
use std::path::Path;

/// Seconds a new version gets to become healthy.
const HEALTH_TIMEOUT: u32 = 90;

/// What the targets need to know.
struct Ctx {
    sh: Shell,
    /// Package and binary name.
    app: String,
    /// Image and service name (lower case).
    name: String,
    cfg: Deploy,
    features: Vec<String>,
    /// The app has files in `migrations/`.
    migrations: bool,
    env: Env,
}

impl Ctx {
    fn new(target: Option<Target>, dry_run: bool) -> CliResult<(Self, Target)> {
        let app = crate::util::package_name()?;
        let cargo = std::fs::read_to_string("Cargo.toml").map_err(|e| e.to_string())?;
        let toml = match std::fs::read_to_string("chyabrung.toml") {
            Ok(s) => s.parse().map_err(|e: toml::de::Error| format!("chyabrung.toml: {}", e.message()))?,
            Err(_) => toml::Table::new(),
        };
        let cfg = config::from_table(&toml)?;
        let target = target.unwrap_or(cfg.target);
        let ctx = Self {
            sh: Shell::new(dry_run),
            name: crate::docker::image_name(&app),
            app,
            cfg,
            features: crate::util::features(&cargo),
            migrations: has_migrations(Path::new("migrations")),
            env: Env::default(),
        };
        Ok((ctx, target))
    }

    /// Read `.env.production`, creating it on the first deploy.
    fn load_env(&mut self, target: Target) -> CliResult {
        let file = self.cfg.env_file.clone();
        let content = match std::fs::read_to_string(&file) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => self.create_env(target, &file)?,
            Err(e) => return Err(format!("cannot read {file}: {e}")),
        };
        self.env = Env::parse(&file, &content)?;
        Ok(())
    }

    fn create_env(&self, target: Target, file: &str) -> CliResult<String> {
        let example = std::fs::read_to_string(".env.example").unwrap_or_default();
        let postgres = target == Target::Docker && self.features.iter().any(|f| f == "postgres");
        let content = env::create(&example, &self.app, postgres);
        if self.sh.dry {
            println!("  {file} does not exist; the first deploy creates it with a new APP_KEY");
            return Ok(content);
        }
        // Ignore it first: the file holds secrets from the moment it exists.
        let ignore = std::fs::read_to_string(".gitignore").unwrap_or_default();
        if let Some(new) = env::gitignore_with(&ignore, file) {
            std::fs::write(".gitignore", new).map_err(|e| format!("cannot write .gitignore: {e}"))?;
        }
        std::fs::write(file, &content).map_err(|e| format!("cannot write {file}: {e}"))?;
        ok(&format!("created {file} with a new APP_KEY. Keep a copy: it is not in git"));
        Ok(content)
    }

    /// Stop on settings that cannot work; print the ones that look wrong.
    fn check_env(&self, target: Target) -> CliResult {
        step(&format!("checking {}", self.cfg.env_file));
        let example = std::fs::read_to_string(".env.example").ok().and_then(|s| Env::parse(".env.example", &s).ok()).unwrap_or_default();
        let found = env::check(&self.env, target, &self.features, &example);
        for (level, text) in &found {
            let mark = if *level == Level::Fail { "\x1b[31m✗\x1b[0m" } else { "\x1b[33m!\x1b[0m" };
            println!("  {mark} {text}");
        }
        match found.iter().filter(|(l, _)| *l == Level::Fail).count() {
            0 => Ok(()),
            n => Err(format!("{n} problem{} in {}; nothing was deployed", if n == 1 { "" } else { "s" }, self.cfg.env_file)),
        }
    }

    /// Build the image `<name>:<release>`.
    fn build_image(&self, release: &str, platform: Option<&str>) -> CliResult {
        self.sh.needs("docker", "https://docs.docker.com/get-docker/")?;
        if self.sh.dry {
            crate::docker::files()?;
        } else {
            crate::docker::write_missing()?;
        }
        step("building the production image");
        let mut cmd = Cmd::new("docker").args(["build", "-t"]).arg(format!("{}:{release}", self.name)).env("DOCKER_BUILDKIT", "1");
        if let Some(p) = platform {
            cmd = cmd.args(["--platform", p]);
        }
        self.sh.run(&cmd.arg("."))
    }

    /// Remove the local images of releases that are no longer kept.
    fn prune_images(&self, live: &str) {
        let Ok(releases) = self.local_images() else { return };
        for old in outdated(&releases, live, self.cfg.keep) {
            let _ = self.sh.read(&Cmd::new("docker").args(["image", "rm"]).arg(format!("{}:{old}", self.name)), "");
        }
    }

    /// Releases with an image on this machine, oldest first.
    fn local_images(&self) -> CliResult<Vec<String>> {
        let out = self.sh.read(&Cmd::new("docker").args(["image", "ls", &self.name, "--format", "{{.Tag}}"]), "20260101000000\n20260102000000")?;
        Ok(sorted_releases(out.lines()))
    }

    /// Ask `<url>/_chy/health` until `release` answers that it is healthy.
    fn wait_until_live(&self, url: &str, release: &str) -> CliResult {
        let url = format!("{url}{}", chyabrung_core::health::HEALTH_PATH);
        let cmd = Cmd::new("curl").args(["-s", "-m", "30", &url]);
        let example = format!("{{\"status\":\"ok\",\"release\":\"{release}\"}}");
        for _ in 0..HEALTH_TIMEOUT / 2 {
            if self.sh.read(&cmd, &example).is_ok_and(|body| is_live(&body, release)) {
                return Ok(());
            }
            self.sh.sleep(2);
        }
        Err(format!("release {release} did not become healthy at {url}"))
    }
}

/// Whether a health response is a healthy one of this release.
fn is_live(body: &str, release: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(body).is_ok_and(|v| v["status"] == "ok" && v["release"] == release)
}

fn has_migrations(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|d| d.flatten().any(|e| e.path().extension().is_some_and(|e| e == "rs")))
}

fn is_release(s: &str) -> bool {
    s.len() == 14 && s.bytes().all(|b| b.is_ascii_digit())
}

fn sorted_releases<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut v: Vec<String> = names.into_iter().map(str::trim).filter(|s| is_release(s)).map(str::to_owned).collect();
    v.sort();
    v.dedup();
    v
}

/// Releases beyond the newest `keep`, never the live one.
fn outdated<'a>(releases: &'a [String], live: &str, keep: usize) -> Vec<&'a str> {
    releases.iter().rev().skip(keep).map(String::as_str).filter(|r| *r != live).collect()
}

/// The release to go back to: `to`, or the one before the live one.
fn previous(releases: &[String], live: &str, to: Option<&str>) -> CliResult<String> {
    match to {
        Some(to) if to == live => Err(format!("{to} is already live")),
        Some(to) if releases.iter().any(|r| r == to) => Ok(to.to_owned()),
        Some(to) => Err(format!("there is no release {to} (see `chy deploy:releases`)")),
        None => releases.iter().rev().find(|r| r.as_str() < live).cloned().ok_or_else(|| format!("there is no release before {live}")),
    }
}

/// Programs the configured target needs (for `chy doctor`).
pub fn tools() -> CliResult<&'static [&'static str]> {
    Ok(match config::from_table(&crate::util::config())?.target {
        Target::Docker => &["docker"],
        Target::Vps => &["ssh", "scp", "tar"],
        Target::Aws => &["docker", "aws"],
        Target::Cloudflare => &["docker", "npx", "curl"],
    })
}

/// `chy deploy`
pub fn run(target: Option<Target>, dry_run: bool) -> CliResult {
    let (mut ctx, target) = Ctx::new(target, dry_run)?;
    let release = chrono::Utc::now().format("%Y%m%d%H%M%S").to_string();
    step(&format!("deploying {} to {} as release {release}{}", ctx.app, target.name(), if dry_run { " (dry run: nothing is changed)" } else { "" }));
    match target {
        Target::Docker => docker::deploy(&mut ctx, &release),
        Target::Vps => vps::deploy(&mut ctx, &release),
        Target::Aws => aws::deploy(&mut ctx, &release),
        Target::Cloudflare => cloudflare::deploy(&mut ctx, &release),
    }
}

/// `chy deploy:rollback`
pub fn rollback(target: Option<Target>, to: Option<&str>, migrations: u32, dry_run: bool) -> CliResult {
    if let Some(to) = to.filter(|t| !is_release(t)) {
        return Err(format!("`{to}` is not a release; `chy deploy:releases` lists them"));
    }
    let (mut ctx, target) = Ctx::new(target, dry_run)?;
    step(&format!("rolling back {} on {}", ctx.app, target.name()));
    match target {
        Target::Docker => docker::rollback(&mut ctx, to, migrations),
        Target::Vps => vps::rollback(&ctx, to, migrations),
        Target::Aws => aws::rollback(&ctx, to, migrations),
        Target::Cloudflare => cloudflare::rollback(&mut ctx, to, migrations),
    }
}

/// `chy deploy:releases`
pub fn releases(target: Option<Target>) -> CliResult {
    let (mut ctx, target) = Ctx::new(target, false)?;
    let (all, live) = match target {
        Target::Docker => docker::releases(&mut ctx)?,
        Target::Vps => vps::releases(&ctx)?,
        Target::Aws => aws::releases(&ctx)?,
        Target::Cloudflare => cloudflare::releases(&ctx)?,
    };
    if all.is_empty() {
        println!("nothing is deployed to {} yet", target.name());
    }
    for r in &all {
        let at = chrono::NaiveDateTime::parse_from_str(r, "%Y%m%d%H%M%S").map(|t| t.format("%Y-%m-%d %H:%M UTC").to_string()).unwrap_or_default();
        println!("{r}  {at}{}", if Some(r) == live.as_ref() { "  \x1b[32mlive\x1b[0m" } else { "" });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A context for dry runs.
    pub fn ctx(toml: &str, env: &str) -> Ctx {
        Ctx {
            sh: Shell::new(true),
            app: "shop".into(),
            name: "shop".into(),
            cfg: config::from_table(&toml.parse().unwrap()).unwrap(),
            features: vec!["postgres".into(), "auth".into()],
            migrations: true,
            env: Env::parse("test", env).unwrap(),
        }
    }

    fn list(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn picks_the_release_to_go_back_to() {
        let all = list(&["20260101000000", "20260102000000", "20260103000000"]);
        assert_eq!(previous(&all, "20260103000000", None).unwrap(), "20260102000000");
        assert_eq!(previous(&all, "20260102000000", None).unwrap(), "20260101000000");
        assert_eq!(previous(&all, "20260101000000", Some("20260103000000")).unwrap(), "20260103000000");
        assert!(previous(&all, "20260101000000", None).is_err());
        assert!(previous(&all, "20260101000000", Some("20260101000000")).is_err());
        assert!(previous(&all, "20260101000000", Some("20250101000000")).is_err());
    }

    #[test]
    fn keeps_recent_releases_and_the_live_one() {
        let all = sorted_releases(["latest", "20260103000000", "20260101000000", "20260102000000", "<none>"]);
        assert_eq!(all, list(&["20260101000000", "20260102000000", "20260103000000"]));
        assert_eq!(outdated(&all, "20260103000000", 2), ["20260101000000"]);
        assert!(outdated(&all, "20260101000000", 2).is_empty());
    }

    #[test]
    fn health_must_come_from_the_new_release() {
        assert!(is_live(r#"{"status":"ok","checks":{},"release":"2"}"#, "2"));
        assert!(!is_live(r#"{"status":"ok","checks":{},"release":"1"}"#, "2"));
        assert!(!is_live(r#"{"status":"failing","checks":{},"release":"2"}"#, "2"));
        assert!(!is_live("<html>", "2"));
    }
}
