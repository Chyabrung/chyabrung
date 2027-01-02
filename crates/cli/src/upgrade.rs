//! Keeping apps and the CLI in step: `chy upgrade`, `chy self-update`,
//! the version check `chy dev` runs, and "who holds this port?".

use crate::util::{ok, run, step, CliResult};
use std::path::{Path, PathBuf};
use std::process::Command;

/// This CLI's version, e.g. `0.2.0`.
pub const CLI_VERSION: &str = env!("CARGO_PKG_VERSION");

const GUIDE: &str = "https://chyabrung.com/docs/upgrading/";

/// `major.minor` of a version (`0.2.3` → `(0, 2)`).
fn series(v: &str) -> Option<(u64, u64)> {
    let mut it = v.trim().trim_start_matches(['^', '~', '=']).split('.');
    Some((it.next()?.parse().ok()?, it.next().and_then(|m| m.parse().ok()).unwrap_or(0)))
}

/// `0.2.1` → `(0, 2, 1)`.
fn triple(v: &str) -> Option<(u64, u64, u64)> {
    let mut it = v.trim().split(['.', '-', '+']);
    Some((it.next()?.parse().ok()?, it.next()?.parse().ok()?, it.next().and_then(|p| p.parse().ok()).unwrap_or(0)))
}

/// The version requirement written for `series` (`0.x` → `"0.x"`, `1.x` → `"1"`).
fn requirement(v: &str) -> String {
    match series(v) {
        Some((0, minor)) => format!("0.{minor}"),
        Some((major, _)) => major.to_string(),
        None => v.to_string(),
    }
}

/// The series an app asks for in its Cargo.toml, if it names one.
fn wanted_series(manifest: &str) -> Option<(u64, u64)> {
    let manifest: toml::Value = toml::from_str(manifest).ok()?;
    let dep = manifest.get("dependencies")?.get("chyabrung")?;
    series(dep.as_str().or_else(|| dep.get("version")?.as_str())?)
}

/// What `chy upgrade` does with an app.
#[derive(Debug, PartialEq)]
enum Plan {
    /// Ask for the series of this `chy`.
    Move,
    /// Stay on the app's major version and take its newest release.
    Stay,
    /// The app is newer than this `chy`: nothing may go back.
    ChyIsOlder,
}

fn plan(app: (u64, u64), chy: (u64, u64), major: bool) -> Plan {
    let zero = app.0 == 0 && chy.0 == 0;
    if app.0 > chy.0 || (zero && app.1 > chy.1) {
        Plan::ChyIsOlder
    } else if app.0 == chy.0 || major {
        Plan::Move
    } else {
        Plan::Stay
    }
}

/// Every version of the crate `name` in `Cargo.lock`.
fn locked_versions(lock: &str, name: &str) -> Vec<String> {
    let name = format!("name = \"{name}\"");
    let after = |(at, _): (usize, &str)| lock.lines().nth(at + 1)?.trim().strip_prefix("version = \"")?.strip_suffix('"').map(str::to_owned);
    lock.lines().enumerate().filter(|(_, l)| l.trim() == name).filter_map(after).collect()
}

/// The resolved `chyabrung` version in `Cargo.lock`, if any: the newest one
/// when a plugin still asks for an older one.
pub fn locked_version(lock: &str) -> Option<String> {
    locked_versions(lock, "chyabrung").into_iter().max_by_key(|v| triple(v))
}

/// What `cargo update -p` takes for the crate `name`. With several versions
/// in `Cargo.lock`, each has to be named.
fn packages(lock: &str, name: &str) -> Vec<String> {
    match locked_versions(lock, name) {
        all if all.len() > 1 => all.iter().map(|v| format!("{name}@{v}")).collect(),
        _ => vec![name.to_string()],
    }
}

/// The `Cargo.toml` of the app's plugins.
fn plugin_manifests() -> Vec<PathBuf> {
    let folders = std::fs::read_dir("plugins").into_iter().flatten().flatten();
    let mut out: Vec<PathBuf> = folders.map(|f| f.path().join("Cargo.toml")).filter(|p| p.is_file()).collect();
    out.sort();
    out
}

/// Rewrite the `chyabrung` / `chyabrung-testing` requirements in a Cargo.toml.
/// Returns the new text and whether anything changed. Path and git
/// dependencies are left alone.
pub fn bump_manifest(manifest: &str, req: &str) -> (String, bool) {
    let mut changed = false;
    // With their line ends, so a file from Windows keeps `\r\n`.
    let out = manifest
        .split_inclusive('\n')
        .map(|line| {
            let t = line.trim_start();
            let is_dep = ["chyabrung =", "chyabrung=", "chyabrung-testing =", "chyabrung-testing="].iter().any(|p| t.starts_with(p));
            if !is_dep || t.contains("path =") || t.contains("git =") {
                return line.to_string();
            }
            let new = replace_version(line, req);
            changed |= new != line;
            new
        })
        .collect();
    (out, changed)
}

/// `chyabrung = "0.1"` or `chyabrung = { version = "0.1", ... }` → `req`.
fn replace_version(line: &str, req: &str) -> String {
    let (key, rest) = match line.split_once('=') {
        Some(kv) => kv,
        None => return line.to_string(),
    };
    let rest_t = rest.trim_start();
    if let Some((_, after)) = rest_t.strip_prefix('"').and_then(|r| r.split_once('"')) {
        return format!("{key}= \"{req}\"{after}");
    }
    if let Some(i) = line.find("version") {
        let after = &line[i..];
        if let (Some(q1), true) = (after.find('"'), after.contains('=')) {
            if let Some(q2) = after[q1 + 1..].find('"') {
                return format!("{}\"{req}\"{}", &line[..i + q1], &after[q1 + 1 + q2 + 1..]);
            }
        }
    }
    line.to_string()
}

/// `chy upgrade`: move the app to the chyabrung version matching this CLI. A
/// new major version can break the app's code, so it needs `--major`.
pub fn upgrade(major: bool) -> CliResult {
    let manifest = std::fs::read_to_string("Cargo.toml").map_err(|_| "no Cargo.toml here: run `chy upgrade` in your app's folder".to_string())?;
    let req = requirement(CLI_VERSION);
    let lock = std::fs::read_to_string("Cargo.lock").unwrap_or_default();
    let before = locked_version(&lock);
    let app = wanted_series(&manifest).or_else(|| before.as_deref().and_then(series));
    let plan = match (app, series(CLI_VERSION)) {
        (Some(app), Some(chy)) => plan(app, chy, major),
        _ => Plan::Move,
    };
    if plan == Plan::ChyIsOlder {
        return Err(format!("this app uses a newer chyabrung than chy {CLI_VERSION}: run `chy self-update` first"));
    }
    let (new, changed) = if plan == Plan::Move { bump_manifest(&manifest, &req) } else { (manifest.clone(), false) };
    if changed {
        std::fs::write("Cargo.toml", new).map_err(|e| format!("cannot write Cargo.toml: {e}"))?;
        ok(&format!("Cargo.toml now asks for chyabrung \"{req}\""));
    } else if !manifest.contains("chyabrung") {
        return Err("this Cargo.toml does not depend on chyabrung".into());
    }
    // The app and its plugins need the same one.
    for path in plugin_manifests().iter().filter(|_| plan == Plan::Move) {
        let shown = path.to_string_lossy().replace('\\', "/");
        let old = std::fs::read_to_string(path).map_err(|e| format!("cannot read {shown}: {e}"))?;
        if let (new, true) = bump_manifest(&old, &req) {
            std::fs::write(path, new).map_err(|e| format!("cannot write {shown}: {e}"))?;
            ok(&format!("{shown} now asks for chyabrung \"{req}\""));
        }
    }
    if let Ok(main) = std::fs::read_to_string("src/main.rs") {
        if main.contains("chyabrung::ui::ssg::") {
            std::fs::write("src/main.rs", main.replace("chyabrung::ui::ssg::", "chyabrung::ssg::")).map_err(|e| format!("src/main.rs: {e}"))?;
            ok("src/main.rs now uses chyabrung::ssg");
        }
    }
    step("updating Cargo.lock…");
    let mut cmd = Command::new("cargo");
    cmd.arg("update");
    for name in ["chyabrung", "chyabrung-testing"].into_iter().filter(|n| manifest.contains(n)) {
        for package in packages(&lock, name) {
            cmd.args(["-p", &package]);
        }
    }
    run(&mut cmd)?;
    let after = std::fs::read_to_string("Cargo.lock").ok().and_then(|l| locked_version(&l));
    match (before, after) {
        (Some(b), Some(a)) if a != b => ok(&format!("chyabrung {b} → {a}")),
        (_, Some(a)) => ok(&format!("chyabrung {a} (already up to date)")),
        _ => {}
    }
    if Path::new("app").is_dir() || manifest.contains("leptos") {
        println!("  \x1b[33mnote:\x1b[0m pages in app/ are gone: move them to HTML views, see docs/views.md");
    }
    if let (Plan::Stay, Some((major, minor))) = (&plan, app) {
        println!("  chyabrung {req} is out. This app stays on version {}, because a new major version can need changes in your code.", requirement(&format!("{major}.{minor}")));
        println!("  To move: read {GUIDE}, then run `chy upgrade --major`");
        return Ok(());
    }
    println!("  release notes: https://github.com/Chyabrung/chyabrung/releases");
    println!("  new features (e.g. `.openapi(...)`) are opt-in; run `cargo build` to check the app");
    Ok(())
}

/// The `chyabrung-cli` that fits an app, as `cargo install --version` wants
/// it: the newest one of the app's series.
fn install_version(app: &str) -> String {
    format!("^{}", requirement(app))
}

/// Warn when the app and the CLI are on different release series.
pub fn check_app_version() {
    let Some(app) = std::fs::read_to_string("Cargo.lock").ok().and_then(|l| locked_version(&l)) else { return };
    let (Some(a), Some(c)) = (triple(&app), triple(CLI_VERSION)) else { return };
    if a.0 < c.0 {
        println!(
            "\x1b[33m!\x1b[0m this app uses chyabrung {app}, but chy is {CLI_VERSION} and writes code for version {}.\n  Move the app: `chy upgrade --major` (first read {GUIDE})\n  Or stay: `cargo install chyabrung-cli --locked --version {}`",
            c.0,
            install_version(&app)
        );
    } else if a < c {
        println!("\x1b[33m!\x1b[0m this app uses chyabrung {app}, chy is {CLI_VERSION}: run `chy upgrade` to update the app");
    } else if (a.0, a.1) > (c.0, c.1) {
        println!("\x1b[33m!\x1b[0m this app uses chyabrung {app}, but chy is {CLI_VERSION}: run `chy self-update`");
    }
}

/// `chy self-update`: install the latest CLI, even while another `chy` runs.
pub fn self_update() -> CliResult {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    // Windows cannot overwrite a running .exe, but it can rename it.
    let old = exe.with_extension("old.exe");
    let moved = cfg!(windows) && {
        let _ = std::fs::remove_file(&old);
        std::fs::rename(&exe, &old).is_ok()
    };
    step(&format!("installing the latest chyabrung-cli (now {CLI_VERSION})…"));
    let result = run(Command::new("cargo").args(["install", "chyabrung-cli", "--locked", "--force"]));
    if result.is_err() && moved && !exe.exists() {
        let _ = std::fs::rename(&old, &exe); // put the working one back
    }
    result?;
    if crate::diagram::program().is_some() {
        run(Command::new("cargo").args(["install", "chyabrung-diagram", "--locked"]))?;
    }
    ok("chy is up to date; in each app run `chy upgrade` to use the new version");
    Ok(())
}

/// Remove the `chy.old.exe` left by a previous self-update (best effort).
pub fn cleanup_old_exe() {
    if let Ok(exe) = std::env::current_exe() {
        let old = exe.with_extension("old.exe");
        if old.exists() {
            let _ = std::fs::remove_file(old);
        }
    }
}

/// Which process listens on `port`, as "name (PID n)", when it can be found.
pub fn port_owner(port: u16) -> Option<String> {
    if cfg!(windows) {
        let out = Command::new("netstat").args(["-ano", "-p", "TCP"]).output().ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        let pid = text.lines().find_map(|l| {
            let cols: Vec<&str> = l.split_whitespace().collect();
            (cols.len() >= 5 && cols[1].ends_with(&format!(":{port}")) && cols[3].eq_ignore_ascii_case("LISTENING")).then(|| cols[4].to_string())
        })?;
        let out = Command::new("tasklist").args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"]).output().ok()?;
        let name = String::from_utf8_lossy(&out.stdout).split(',').next().map(|s| s.trim().trim_matches('"').to_string()).filter(|s| !s.is_empty());
        Some(match name {
            Some(n) => format!("{n} (PID {pid})"),
            None => format!("PID {pid}"),
        })
    } else {
        let out = Command::new("lsof").args(["-nP", &format!("-iTCP:{port}"), "-sTCP:LISTEN", "-Fpc"]).output().ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        let pid = text.lines().find_map(|l| l.strip_prefix('p'))?.to_string();
        let name = text.lines().find_map(|l| l.strip_prefix('c')).unwrap_or("process");
        Some(format!("{name} (PID {pid})"))
    }
}

/// The command that stops a process, for the hint.
pub fn stop_hint(owner: &str) -> String {
    let pid = owner.rsplit("PID ").next().unwrap_or("").trim_end_matches(')');
    if cfg!(windows) {
        format!("Stop-Process -Id {pid}")
    } else {
        format!("kill {pid}")
    }
}

/// The port the app will listen on (`APP_PORT`, `[app] port`, default 2007).
pub fn app_port() -> u16 {
    let _ = dotenvy::dotenv();
    if let Some(p) = std::env::var("APP_PORT").ok().and_then(|p| p.parse().ok()) {
        return p;
    }
    crate::util::config()
        .get("app")
        .and_then(|a| a.get("port"))
        .and_then(|p| match p {
            toml::Value::Integer(i) => u16::try_from(*i).ok(),
            toml::Value::String(s) => chyabrung_core::config::interpolate(s).parse().ok(),
            _ => None,
        })
        .unwrap_or(2007)
}

/// Before starting: is the port free? If not, say who has it and how to stop it.
pub fn check_port(port: u16) -> CliResult {
    // Windows lets a test bind succeed next to some existing listeners, so
    // also ask the OS who is listening.
    let owner = port_owner(port);
    let bind_ok = std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() && std::net::TcpListener::bind(("0.0.0.0", port)).is_ok();
    if bind_ok && owner.is_none() {
        return Ok(());
    }
    let mut msg = format!("port {port} is already in use");
    match owner {
        Some(owner) => {
            msg.push_str(&format!(" by {owner}.\n  Probably another `chy dev` is still running in another terminal: press Ctrl-C there, or run `{}`.", stop_hint(&owner)));
        }
        None => msg.push_str(".\n  Probably another `chy dev` is still running in another terminal: press Ctrl-C there."),
    }
    msg.push_str("\n  To run this app next to it, use another port: set APP_PORT=2008 in .env");
    Err(msg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(requirement("0.2.0"), "0.2");
        assert_eq!(requirement("1.4.2"), "1");
        assert_eq!(series("^0.1"), Some((0, 1)));
        let lock = "[[package]]\nname = \"chyabrung\"\nversion = \"0.1.0\"\nsource = \"x\"\n";
        assert_eq!(locked_version(lock).as_deref(), Some("0.1.0"));
        assert_eq!(packages(lock, "chyabrung"), ["chyabrung"]);
        let two = format!("{lock}\n[[package]]\nname = \"chyabrung\"\nversion = \"0.10.2\"\n\n[[package]]\nname = \"chyabrung-core\"\nversion = \"0.11.0\"\n");
        assert_eq!(locked_version(&two).as_deref(), Some("0.10.2"));
        assert_eq!(packages(&two, "chyabrung"), ["chyabrung@0.1.0", "chyabrung@0.10.2"]);
        assert_eq!(locked_version(""), None);
    }

    #[test]
    fn a_new_major_version_is_asked_for() {
        assert_eq!(plan((0, 3), (0, 4), false), Plan::Move);
        assert_eq!(plan((1, 2), (1, 5), false), Plan::Move);
        assert_eq!(plan((1, 0), (1, 5), true), Plan::Move, "`--major` without a new one is a normal upgrade");
        assert_eq!(plan((0, 9), (1, 0), false), Plan::Stay);
        assert_eq!(plan((1, 0), (2, 0), false), Plan::Stay, "\"1\" in Cargo.toml reads as 1.0");
        assert_eq!(plan((1, 4), (2, 0), true), Plan::Move);
        for major in [false, true] {
            assert_eq!(plan((2, 0), (1, 9), major), Plan::ChyIsOlder);
            assert_eq!(plan((0, 4), (0, 3), major), Plan::ChyIsOlder);
        }
        assert_eq!(install_version("1.4.2"), "^1");
        assert_eq!(install_version("0.9.1"), "^0.9");
    }

    #[test]
    fn reads_the_series_of_an_app() {
        let of = |dep: &str| wanted_series(&format!("[dependencies]\n{dep}\n"));
        assert_eq!(of("chyabrung = \"1\""), Some((1, 0)));
        assert_eq!(of("chyabrung = { version = \"0.3\", features = [\"postgres\"] }"), Some((0, 3)));
        assert_eq!(of("chyabrung = { path = \"../chyabrung\" }"), None);
        assert_eq!(of("serde = \"1\""), None);
    }

    #[test]
    fn bumps_manifest() {
        let m = "[dependencies]\nchyabrung = { version = \"0.1\", features = [\"sqlite\"] }\nchyabrung-core = \"0.1\"\nserde = \"1\"\n\n[dev-dependencies]\nchyabrung-testing = \"0.1\"\nlocal = { path = \"x\" }\n";
        let (out, changed) = bump_manifest(m, "0.2");
        assert!(changed);
        assert!(out.contains("chyabrung = { version = \"0.2\", features = [\"sqlite\"] }"));
        assert!(out.contains("chyabrung-testing = \"0.2\""));
        assert!(out.contains("chyabrung-core = \"0.1\""), "only the facade and testing crates are touched");
        let (_, again) = bump_manifest(&out, "0.2");
        assert!(!again);
        let (_, path) = bump_manifest("chyabrung = { path = \"../chyabrung\" }\n", "0.2");
        assert!(!path);
        let (kept, _) = bump_manifest("chyabrung = \"0.1\" # the framework\n", "0.2");
        assert_eq!(kept, "chyabrung = \"0.2\" # the framework\n");
        let (windows, _) = bump_manifest("[dependencies]\r\nchyabrung = \"0.1\"\r\n", "0.2");
        assert_eq!(windows, "[dependencies]\r\nchyabrung = \"0.2\"\r\n");
    }
}
