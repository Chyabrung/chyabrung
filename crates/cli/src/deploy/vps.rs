//! `--target vps`: your own Ubuntu or Debian server over SSH.
//!
//! On the server, `/opt/<app>` holds `releases/<release>`, `shared/` (the
//! settings, `storage/` and SQLite files, kept across releases) and `run/`.
//! The new version starts on a second port; Nginx switches to it when it is
//! healthy, and only then the old one stops.

use super::config::{Build, Target, Vps};
use super::shell::Cmd;
use super::{docker::done, sorted_releases, Ctx};
use crate::util::{step, CliResult};
use std::path::Path;

/// What the app reads at runtime, next to its binary.
const ASSETS: &[&str] = &["public", "dist/rust", "dist/react", "dist/compressed", "templates", "views", "lang", "chyabrung.toml"];

const LIB: &str = include_str!("../../assets/deploy/lib.sh");
const DEPLOY: &str = include_str!("../../assets/deploy/deploy.sh");
const ROLLBACK: &str = include_str!("../../assets/deploy/rollback.sh");
const RELEASES: &str = include_str!("../../assets/deploy/releases.sh");

const HOST_HELP: &str = "which server? Add it to chyabrung.toml:

[deploy.vps]
host = \"203.0.113.10\"
domain = \"shop.example.com\"
email = \"you@example.com\"

domain and email turn on HTTPS";

/// These values end up in shell scripts and server settings.
fn check(v: &Vps, path: &str) -> CliResult {
    if v.host.is_empty() {
        return Err(HOST_HELP.into());
    }
    let plain = |s: &str, extra: &str| !s.is_empty() && !s.starts_with('-') && s.chars().all(|c| c.is_ascii_alphanumeric() || extra.contains(c));
    let bad = |key: &str, value: &str| Err(format!("[deploy.vps] {key} = \"{value}\" is not valid"));
    if !plain(&v.host, ".-:") {
        return bad("host", &v.host);
    }
    if !plain(&v.user, "._-") {
        return bad("user", &v.user);
    }
    if let Some(d) = v.domain.as_deref().filter(|d| !plain(d, ".-")) {
        return bad("domain", d);
    }
    if let Some(e) = v.email.as_deref().filter(|e| !plain(e, "@.+_-")) {
        return bad("email", e);
    }
    if !path.starts_with('/') || path.split('/').filter(|p| !p.is_empty()).count() < 2 || !plain(path, "/._-") || path.contains("..") {
        return bad("path", path);
    }
    if v.port == 0 || v.port == u16::MAX {
        return bad("port", &v.port.to_string());
    }
    Ok(())
}

fn base(ctx: &Ctx) -> CliResult<String> {
    let path = ctx.cfg.vps.path.clone().unwrap_or_else(|| format!("/opt/{}", ctx.app)).trim_end_matches('/').to_string();
    check(&ctx.cfg.vps, &path)?;
    ctx.sh.needs("ssh", "install OpenSSH")?;
    ctx.sh.needs("scp", "install OpenSSH")?;
    Ok(path)
}

fn ssh(v: &Vps, command: &str) -> Cmd {
    Cmd::new("ssh").args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=15", &format!("{}@{}", v.user, v.host), command])
}

/// The systemd unit; `%i` is the port. The app runs as its own user, never as root.
pub fn systemd_unit(app: &str, base: &str) -> String {
    format!(
        "[Unit]
Description={app} on port %i
After=network-online.target
Wants=network-online.target

[Service]
User={app}
Group={app}
WorkingDirectory={base}/run/%i
Environment=APP_ENV=production APP_HOST=127.0.0.1 APP_PORT=%i TRUST_PROXY=x-real-ip
ExecStart={base}/run/%i/{app}
Restart=always
RestartSec=2
KillSignal=SIGTERM
TimeoutStopSec=35
NoNewPrivileges=true
PrivateTmp=true
ProtectSystem=full
ProtectHome=true
LimitNOFILE=65535

[Install]
WantedBy=multi-user.target
"
    )
}

/// The Nginx site in front of the app.
pub fn nginx_site(app: &str, domain: Option<&str>) -> String {
    let (default, name) = match domain {
        Some(d) => ("", d),
        None => (" default_server", "_"),
    };
    format!(
        "map $http_upgrade $connection_upgrade {{
    default upgrade;
    ''      close;
}}

server {{
    listen 80{default};
    listen [::]:80{default};
    server_name {name};
    # The app has its own limits: `body_limit`, and `max_upload` of a disk.
    client_max_body_size 0;
    proxy_request_buffering off;

    location / {{
        proxy_pass http://{app}_upstream;
        proxy_http_version 1.1;
        proxy_set_header Host $host;
        proxy_set_header X-Real-IP $remote_addr;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;
        proxy_set_header X-Forwarded-Host $host;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection $connection_upgrade;
        proxy_buffering off;
        proxy_read_timeout 3600s;
    }}
}}
"
    )
}

/// A script with its variables on top. `$1` is the staging folder.
fn script(ctx: &Ctx, base: &str, vars: &[(&str, String)], body: &str) -> String {
    let mut s = String::from("set -euo pipefail\nstage=${1:-}\n");
    let common = [
        ("app", ctx.app.clone()),
        ("base", base.to_string()),
        ("port", ctx.cfg.vps.port.to_string()),
        ("health_path", chyabrung_core::health::HEALTH_PATH.to_string()),
        ("health_timeout", super::HEALTH_TIMEOUT.to_string()),
    ];
    for (k, v) in common.iter().chain(vars) {
        s.push_str(&format!("{k}='{}'\n", v.replace('\'', "'\\''")));
    }
    // A checkout on Windows may have CRLF line ends, which bash rejects.
    s + &format!("\n{LIB}\n{body}").replace("\r\n", "\n")
}

fn deploy_script(ctx: &Ctx, base: &str, release: &str) -> CliResult<String> {
    let v = &ctx.cfg.vps;
    let cargo = std::fs::read_to_string("Cargo.toml").map_err(|e| e.to_string())?;
    let profile: Vec<String> = crate::util::release_profile(&cargo).iter().map(|(k, v)| format!("{k}={v}")).collect();
    let vars = [
        ("release", release.to_string()),
        ("domain", v.domain.clone().unwrap_or_default()),
        ("email", v.email.clone().unwrap_or_default()),
        ("build", if v.build == Build::Remote { "remote" } else { "local" }.to_string()),
        ("migrations", u8::from(ctx.migrations).to_string()),
        ("keep", ctx.cfg.keep.to_string()),
        ("profile", profile.join(" ")),
        ("locked", if Path::new("Cargo.lock").exists() { "--locked" } else { "" }.to_string()),
        ("assets", ASSETS.join(" ")),
    ];
    Ok(script(ctx, base, &vars, DEPLOY))
}

/// Runs scripts in a new folder on the server that only the deploy user can
/// open (unlike `/tmp`). The scripts delete it when they end.
struct Stage<'a> {
    ctx: &'a Ctx,
    dir: String,
}

impl<'a> Stage<'a> {
    fn new(ctx: &'a Ctx, id: &str) -> CliResult<Self> {
        let dir = format!(".chy-staging/{}-{id}", ctx.app);
        ctx.sh.run(&ssh(&ctx.cfg.vps, &format!("umask 077 && mkdir -p {dir}")))
            .map_err(|e| format!("{e}\n  cannot log in to {}: check host, user and your SSH key", ctx.cfg.vps.host))?;
        Ok(Self { ctx, dir })
    }

    fn put(&self, name: &str, content: &str) -> CliResult {
        self.ctx.sh.run(&ssh(&self.ctx.cfg.vps, &format!("umask 077 && cat > {}/{name}", self.dir)).stdin(content))
    }

    fn upload(&self, file: &str, name: &str) -> CliResult {
        let v = &self.ctx.cfg.vps;
        let host = if v.host.contains(':') { format!("[{}]", v.host) } else { v.host.clone() };
        self.ctx.sh.run(&Cmd::new("scp").args(["-q", "-o", "BatchMode=yes", file, &format!("{}@{host}:{}/{name}", v.user, self.dir)]))
    }

    fn run(&self, script: &str) -> CliResult {
        self.put("run.sh", script)?;
        let sudo = if self.ctx.cfg.vps.user == "root" { "" } else { "sudo -n -H " };
        self.ctx.sh.run(&ssh(&self.ctx.cfg.vps, &format!("{sudo}bash \"$HOME/{0}/run.sh\" \"$HOME/{0}\"", self.dir)))
            .map_err(|_| "the server reported a problem (see above)".to_string())
    }
}

/// Build what is sent to the server; returns the archive.
fn package(ctx: &Ctx, release: &str) -> CliResult<String> {
    let v = &ctx.cfg.vps;
    let archive = format!("target/deploy/{release}.tgz");
    if ctx.sh.dry {
        println!("  build the CSS and the views' Rust scripts here, and the app {}", if v.build == Build::Remote { "on the server" } else { "here" });
        return Ok(archive);
    }
    ctx.sh.needs("tar", "it is part of Windows 10, macOS and Linux")?;
    crate::build::assets()?;
    if Path::new("style/app.css").exists() && !Path::new("public/app.css").exists() {
        return Err("public/app.css was not built, so the app would have no styles (see `chy doctor`)".into());
    }
    std::fs::create_dir_all("target/deploy").map_err(|e| e.to_string())?;
    if v.build == Build::Remote {
        crate::docker::check_standalone(&std::fs::read_to_string("Cargo.toml").map_err(|e| e.to_string())?)?;
        step("packing the sources");
        let skip = ["./target", "./.git", "./storage", "./database/*.sqlite*", "./node_modules", "./bin", "./.env*", "*.db", "*.db-*"];
        let cmd = Cmd::new("tar").args(["-czf", &archive]).args(skip.map(|s| format!("--exclude={s}"))).arg(".");
        ctx.sh.run(&cmd)?;
        return Ok(archive);
    }
    if cfg!(windows) && v.triple.is_none() {
        return Err("a build on Windows makes a Windows program. Remove `build = \"local\"` to build on the server, or set `triple = \"x86_64-unknown-linux-gnu\"` with a Linux linker".into());
    }
    step("building the release binary");
    let mut cmd = Cmd::new("cargo").args(["build", "--release", "--bin", &ctx.app]);
    if let Some(t) = &v.triple {
        cmd = cmd.args(["--target", t]);
    }
    for (k, v) in crate::util::release_profile(&std::fs::read_to_string("Cargo.toml").unwrap_or_default()) {
        cmd = cmd.env(k, *v);
    }
    ctx.sh.run(&cmd)?;
    let target = crate::build::target_dir();
    let dir = v.triple.as_ref().map_or(format!("{target}/release"), |t| format!("{target}/{t}/release"));
    let present = ASSETS.iter().filter(|a| Path::new(a).exists()).copied();
    ctx.sh.run(&Cmd::new("tar").args(["-czf", &archive, "-C", &dir, &ctx.app, "-C"]).arg(cwd()?).args(present))?;
    Ok(archive)
}

fn cwd() -> CliResult<String> {
    std::env::current_dir().map(|d| d.to_string_lossy().into_owned()).map_err(|e| e.to_string())
}

pub fn deploy(ctx: &mut Ctx, release: &str) -> CliResult {
    let base = base(ctx)?;
    let v = ctx.cfg.vps.clone();
    // Without a local file, keep the settings (and APP_KEY) already on the server.
    let on_server = !ctx.sh.dry
        && !Path::new(&ctx.cfg.env_file).exists()
        && ctx.sh.read(&ssh(&v, &format!("if [ -d {base}/shared ]; then echo yes; else echo no; fi")), "no")? == "yes";
    if on_server {
        println!("  no {} here; the server keeps its settings", ctx.cfg.env_file);
    } else {
        ctx.load_env(Target::Vps)?;
        ctx.check_env(Target::Vps)?;
    }
    if v.domain.is_none() {
        println!("  \x1b[33m!\x1b[0m no domain: the app gets no HTTPS, and browsers drop login cookies without it");
    }
    let (unit, site) = (systemd_unit(&ctx.app, &base), nginx_site(&ctx.app, v.domain.as_deref()));
    let script = deploy_script(ctx, &base, release)?;
    if ctx.sh.dry {
        println!("\n# /etc/systemd/system/{}@.service\n{unit}\n# /etc/nginx/sites-available/{}\n{site}\n# script run on {}\n{script}", ctx.app, ctx.app, v.host);
    }
    let archive = package(ctx, release)?;
    step(&format!("uploading to {}", v.host));
    let stage = Stage::new(ctx, release)?;
    let sent = stage.upload(&archive, "release.tgz");
    let _ = std::fs::remove_file(&archive);
    sent?;
    if !on_server {
        let content = if ctx.sh.dry { String::new() } else { std::fs::read_to_string(&ctx.cfg.env_file).map_err(|e| e.to_string())? };
        stage.put("env", &content)?;
    }
    stage.put("service", &unit)?;
    stage.put("nginx", &site)?;
    step("installing on the server");
    stage.run(&script)?;
    let url = v.domain.as_ref().map_or(format!("http://{}", v.host), |d| format!("{}://{d}", if v.email.is_some() { "https" } else { "http" }));
    done(ctx, &format!("deployed {release} → {url}"))
}

pub fn rollback(ctx: &Ctx, to: Option<&str>, migrations: u32) -> CliResult {
    let base = base(ctx)?;
    let vars = [("to", to.unwrap_or_default().to_string()), ("batches", migrations.to_string())];
    let script = script(ctx, &base, &vars, ROLLBACK);
    if ctx.sh.dry {
        println!("{script}");
    }
    Stage::new(ctx, "rollback")?.run(&script)?;
    done(ctx, "rolled back")
}

pub fn releases(ctx: &Ctx) -> CliResult<(Vec<String>, Option<String>)> {
    let base = base(ctx)?;
    let out = ctx.sh.read(&ssh(&ctx.cfg.vps, "bash -s").stdin(script(ctx, &base, &[], RELEASES)), "kept 20260101000000\nlive 20260102000000")?;
    let live = out.lines().find_map(|l| l.strip_prefix("live ")).map(str::to_owned);
    Ok((sorted_releases(out.lines().filter_map(|l| l.split(' ').nth(1))), live))
}

#[cfg(test)]
mod tests {
    use super::super::tests::ctx;
    use super::*;

    const TOML: &str = "[deploy.vps]\nhost = \"1.2.3.4\"\ndomain = \"example.com\"\nemail = \"a@example.com\"\nport = 9000";

    #[test]
    fn app_runs_unprivileged() {
        let unit = systemd_unit("shop", "/opt/shop");
        assert!(unit.contains("User=shop\nGroup=shop") && unit.contains("ProtectSystem=full"));
        assert!(unit.contains("ExecStart=/opt/shop/run/%i/shop") && unit.contains("APP_PORT=%i"));
        assert!(unit.contains("TRUST_PROXY=x-real-ip"), "visitors share one rate limit without it");
    }

    #[test]
    fn nginx_with_and_without_a_domain() {
        let site = nginx_site("shop", Some("example.com"));
        assert!(site.contains("server_name example.com;") && site.contains("Upgrade $http_upgrade") && !site.contains("default_server"));
        assert!(site.contains("client_max_body_size 0;"), "uploads would stop before the limits of the app");
        assert!(nginx_site("shop", None).contains("listen 80 default_server;"));
    }

    #[test]
    fn script_has_its_settings_and_unix_line_ends() {
        let s = deploy_script(&ctx(TOML, ""), "/opt/shop", "20260101000000").unwrap();
        for part in ["port='9000'", "release='20260101000000'", "domain='example.com'", "migrations='1'", "health_path='/_chy/health'"] {
            assert!(s.contains(part), "{part}");
        }
        assert!(!s.contains('\r') && !s.contains("/tmp/"));
    }

    #[test]
    fn settings_cannot_break_out_of_the_scripts() {
        let v = |host: &str, domain: &str| Vps { host: host.into(), domain: Some(domain.into()), ..Vps::default() };
        assert!(check(&v("1.2.3.4", "example.com"), "/opt/shop").is_ok());
        assert!(check(&v("", "example.com"), "/opt/shop").unwrap_err().contains("[deploy.vps]"));
        assert!(check(&v("-oProxyCommand=x", "example.com"), "/opt/shop").is_err());
        assert!(check(&v("1.2.3.4", "a.com; rm -rf /"), "/opt/shop").is_err());
        for path in ["/", "/opt", "opt/shop", "/opt/../etc", "/opt/a b"] {
            assert!(check(&v("1.2.3.4", "example.com"), path).is_err(), "{path}");
        }
    }

    #[test]
    fn rollback_plan() {
        let c = ctx(TOML, "");
        rollback(&c, None, 1).unwrap();
        assert!(c.sh.shown().contains("bash \"$HOME/.chy-staging/shop-rollback/run.sh\""), "{}", c.sh.shown());
    }
}
