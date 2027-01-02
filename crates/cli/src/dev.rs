//! `chy dev`: build, run, watch, rebuild, restart and live-reload the browser.

use crate::util::{ok, step, CliResult};
use chyabrung_core::prelude::*;
use chyabrung_core::sse::{Event, Sse};
use notify::{RecursiveMode, Watcher};
use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use tokio::sync::broadcast;

/// What makes the app change, in its folder.
const WATCH: &[&str] = &["src", "views", "lang", "templates", "migrations", "plugins", "public", "chyabrung.toml", "Cargo.toml", ".env"];

/// How to compile the app.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    Dev,
    /// `chy dev --turbo`: a development build that skips debug symbols.
    Turbo,
    Release,
}

/// Build with cargo and return the path of the produced binary.
pub fn cargo_build(profile: Profile, features: Option<&str>) -> CliResult<PathBuf> {
    let mut cmd = Command::new("cargo");
    cmd.arg("build").arg("--message-format=json-render-diagnostics");
    match profile {
        Profile::Dev => {}
        Profile::Turbo => {
            cmd.env("CARGO_PROFILE_DEV_DEBUG", "0");
        }
        Profile::Release => {
            cmd.arg("--release");
            let cargo = std::fs::read_to_string("Cargo.toml").unwrap_or_default();
            cmd.envs(crate::util::release_profile(&cargo).iter().copied());
        }
    }
    if let Some(f) = features {
        cmd.args(["--features", f]);
    }
    cmd.stdout(Stdio::piped()).stderr(Stdio::inherit());
    let out = cmd.output().map_err(|e| format!("failed to run cargo: {e}"))?;
    if !out.status.success() {
        return Err("build failed".into());
    }
    let cargo = std::fs::read_to_string("Cargo.toml").unwrap_or_default();
    app_binary(&String::from_utf8_lossy(&out.stdout), &cargo)
        .ok_or_else(|| "cargo produced no binary (is this an application crate?)".into())
}

/// The app's own program among those cargo built: `default-run`, else the one
/// made from `src/main.rs`. Cargo lists them in the order they finish, so
/// `src/bin/seed.rs` can come last.
fn app_binary(messages: &str, cargo_toml: &str) -> Option<PathBuf> {
    let manifest: toml::Table = cargo_toml.parse().unwrap_or_default();
    let default_run = manifest.get("package").and_then(|p| p.get("default-run")).and_then(|n| n.as_str());
    let built: Vec<serde_json::Value> = messages
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .filter(|v: &serde_json::Value| v["reason"] == "compiler-artifact" && v["executable"].is_string())
        .collect();
    let is_app = |v: &&serde_json::Value| match default_run {
        Some(name) => v["target"]["name"] == name,
        None => v["target"]["src_path"].as_str().is_some_and(|p| Path::new(p).ends_with("src/main.rs")),
    };
    let app = built.iter().find(is_app).or(built.last())?;
    app["executable"].as_str().map(PathBuf::from)
}

/// Compile the views' Rust scripts and React components. Errors are shown but do not stop the server.
fn build_scripts() {
    for built in [crate::react::build(false), crate::scripts::build(false)] {
        if let Err(e) = built {
            eprintln!("{e}");
        }
    }
}

/// Build the server and the views' Rust scripts at the same time.
fn build_all(profile: Profile, features: Option<&str>) -> CliResult<PathBuf> {
    std::thread::scope(|s| {
        s.spawn(build_scripts);
        cargo_build(profile, features)
    })
}

/// Copy the built binary to `chy-dev/` next to it and return the copy.
/// Windows locks a running program's file, so running the original would make
/// every rebuild fail.
fn dev_copy(exe: &Path) -> CliResult<PathBuf> {
    let dir = exe.with_file_name("chy-dev");
    let copy = dir.join(exe.file_name().unwrap_or_default());
    std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::copy(exe, &copy))
        .map_err(|e| format!("cannot copy the app to {}: {e}", copy.display()))?;
    Ok(copy)
}

/// The environment `chy dev` was started with. `.env` is not part of it, so
/// the app reads the current `.env` each time it starts.
type StartEnv = Vec<(OsString, OsString)>;

fn spawn_app(exe: &Path, reload_url: &str, start_env: &StartEnv) -> CliResult<Child> {
    let exe = dev_copy(exe)?;
    // Start over: what was found in the previous build can be fixed by now.
    let findings = crate::optimize::findings_file();
    if let Some(dir) = findings.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::remove_file(&findings);
    Command::new(&exe)
        .env_clear()
        .envs(start_env.iter().cloned())
        .env("CHY_LIVE_RELOAD", reload_url)
        .env(chyabrung_core::performance::FINDINGS_FILE, &findings)
        // The app exits when this pipe closes, i.e. when `chy dev` ends in
        // any way (see `exit_with_dev_parent` in chyabrung-core).
        .env("CHY_DEV_PARENT_PIPE", "1")
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to start {}: {e}", exe.display()))
}

/// The path from the folder of the app.
fn inside(path: &Path) -> PathBuf {
    let dir = std::env::current_dir().unwrap_or_default();
    let path = path.strip_prefix(dir).unwrap_or(path);
    path.strip_prefix(".").unwrap_or(path).to_path_buf()
}

fn relevant(path: &Path) -> bool {
    let watched = inside(path).components().next().is_some_and(|c| WATCH.iter().any(|w| c.as_os_str() == *w));
    watched && !path.to_string_lossy().ends_with('~') && !inside(path).components().any(|c| c.as_os_str() == "target" || c.as_os_str() == ".git")
}

/// Views, mail designs and public files are read by the running app: a change
/// to them only needs the browser to update the page.
fn needs_build(path: &Path) -> bool {
    let path = inside(path);
    !["views", "lang", "templates", "public"].iter().any(|dir| path.starts_with(dir))
}

/// Watch the folders of `WATCH` that are not in `watched` yet: `lang/` and
/// others are often made while `chy dev` runs.
fn watch_folders(watcher: &mut impl Watcher, watched: &mut HashSet<&'static str>) {
    watched.retain(|folder| Path::new(folder).is_dir());
    for folder in WATCH {
        if Path::new(folder).is_dir() && !watched.contains(folder) && watcher.watch(Path::new(folder), RecursiveMode::Recursive).is_ok() {
            watched.insert(folder);
        }
    }
}

/// Whether the app has ended by itself, such as after a failed migration.
fn has_stopped(app: &mut Child) -> bool {
    !matches!(app.try_wait(), Ok(None))
}

/// Run the dev loop.
pub fn run(features: Option<&str>, turbo: bool, reload_port: u16) -> CliResult {
    let start_env: StartEnv = std::env::vars_os().collect();
    let profile = if turbo { Profile::Turbo } else { Profile::Dev };
    crate::util::package_name()?;
    crate::upgrade::check_app_version();
    // Fail early, with the process to stop, instead of a bind error after the build.
    crate::upgrade::check_port(crate::upgrade::app_port())?;
    if let Err(e) = crate::upgrade::check_port(reload_port) {
        let first = e.lines().next().unwrap_or("").to_string();
        println!("[33m![0m live reload is off: {first}");
    }
    let rt = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    let (tx, _) = broadcast::channel::<()>(16);

    // Live-reload SSE server.
    let reload_url = format!("http://127.0.0.1:{reload_port}/_chy/livereload");
    {
        let tx = tx.clone();
        rt.spawn(async move {
            let livereload = move || {
                let rx = tx.subscribe();
                async move {
                    let stream = futures_util::stream::unfold(rx, |mut rx| async move {
                        match rx.recv().await {
                            Ok(()) | Err(broadcast::error::RecvError::Lagged(_)) => Some((Event::default().data("reload"), rx)),
                            Err(_) => None,
                        }
                    });
                    Sse::new(stream).keep_alive(Duration::from_secs(15))
                }
            };
            let app = App::bare().middleware(cors()).routes(|route| {
                route.get("/_chy/livereload", livereload);
            });
            if let Err(e) = app.try_listen(&format!("127.0.0.1:{reload_port}")).await {
                eprintln!("live reload disabled: {}", e.message());
            }
        });
    }

    // Tailwind in watch mode.
    let mut tailwind = if Path::new("style/app.css").exists() {
        tailwind_watch()
    } else {
        None
    };

    // File watcher.
    let (fs_tx, fs_rx) = mpsc::channel();
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if let Ok(ev) = res {
            if !matches!(ev.kind, notify::EventKind::Access(_)) && ev.paths.iter().any(|p| relevant(p)) {
                let _ = fs_tx.send(ev.paths.iter().any(|p| relevant(p) && needs_build(p)));
            }
        }
    })
    .map_err(|e| format!("cannot watch files: {e}"))?;
    // The folder of the app itself: for its files, and for new folders.
    watcher.watch(Path::new("."), RecursiveMode::NonRecursive).map_err(|e| format!("cannot watch files: {e}"))?;
    let mut watched = HashSet::new();
    watch_folders(&mut watcher, &mut watched);

    let tables = crate::schema_check::Watch::default();
    step("building…");
    // The app and its program.
    let mut running = match build_all(profile, features) {
        Ok(exe) => {
            let app = spawn_app(&exe, &reload_url, &start_env)?;
            tables.app_started(start_env.clone());
            Some((app, exe))
        }
        Err(e) => {
            eprintln!("{e} — waiting for changes");
            None
        }
    };
    ok(&format!("watching for changes (live reload on :{reload_port}); Ctrl-C to stop"));

    while let Ok(mut build) = fs_rx.recv() {
        watch_folders(&mut watcher, &mut watched);
        // Debounce bursts of events.
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(300) {
            if let Ok(b) = fs_rx.recv_timeout(Duration::from_millis(100)) {
                build |= b;
            }
        }
        watch_folders(&mut watcher, &mut watched);
        if let Some((app, exe)) = running.as_mut().filter(|_| !build) {
            build_scripts();
            if has_stopped(app) {
                step("the app had stopped; starting it again");
                *app = spawn_app(exe, &reload_url, &start_env)?;
                tables.app_started(start_env.clone());
                let _ = tx.send(());
                continue;
            }
            let _ = tx.send(());
            ok("page updated");
            continue;
        }
        step("change detected, rebuilding…");
        match build_all(profile, features) {
            Ok(exe) => {
                if let Some((mut c, _)) = running.take() {
                    let _ = c.kill();
                    let _ = c.wait();
                }
                running = Some((spawn_app(&exe, &reload_url, &start_env)?, exe));
                tables.app_started(start_env.clone());
                // The browser waits until the app answers.
                let _ = tx.send(());
                ok("restarted");
            }
            Err(e) => eprintln!("{e} — keeping the previous version running"),
        }
    }
    if let Some((mut c, _)) = running {
        let _ = c.kill();
    }
    if let Some(t) = tailwind.as_mut() {
        let _ = t.kill();
    }
    Ok(())
}

fn tailwind_watch() -> Option<Child> {
    let bin = if crate::util::which("tailwindcss") {
        Some((PathBuf::from("tailwindcss"), vec![]))
    } else if Path::new("bin/tailwindcss").exists() || Path::new("bin/tailwindcss.exe").exists() {
        Some((PathBuf::from(if cfg!(windows) { "bin/tailwindcss.exe" } else { "bin/tailwindcss" }), vec![]))
    } else if crate::util::which("npx") && Path::new("node_modules/tailwindcss").is_dir() {
        Some((PathBuf::from(if cfg!(windows) { "npx.cmd" } else { "npx" }), vec!["@tailwindcss/cli".to_string()]))
    } else {
        eprintln!("tailwind: CLI not found; download it to ./bin/tailwindcss to enable CSS rebuilds");
        None
    }?;
    let (exe, mut args) = bin;
    args.extend(["-i", "style/app.css", "-o", "public/app.css", "--watch"].map(String::from));
    Command::new(exe).args(args).stdout(Stdio::null()).spawn().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_the_app_and_not_its_other_programs() {
        let built = |name: &str, src: &str| {
            serde_json::json!({
                "reason": "compiler-artifact",
                "target": { "name": name, "src_path": format!("/shop/{src}") },
                "executable": format!("/shop/target/debug/{name}"),
            })
            .to_string()
        };
        let (app, seed) = (built("shop", "src/main.rs"), built("seed", "src/bin/seed.rs"));
        let library = r#"{"reason":"compiler-artifact","target":{"name":"shop","src_path":"/shop/src/lib.rs"},"executable":null}"#;
        let plain = "[package]\nname = \"shop\"\n";
        for messages in [format!("{library}\n{app}\n{seed}"), format!("{seed}\n{library}\n{app}")] {
            assert_eq!(app_binary(&messages, plain), Some("/shop/target/debug/shop".into()));
            assert_eq!(app_binary(&messages, "[package]\ndefault-run = \"shop\"\n"), Some("/shop/target/debug/shop".into()));
            assert_eq!(app_binary(&messages, "[package]\ndefault-run = \"seed\"\n"), Some("/shop/target/debug/seed".into()));
        }
        assert_eq!(app_binary(&seed, plain), Some("/shop/target/debug/seed".into()));
        assert_eq!(app_binary(library, plain), None);
    }

    #[test]
    fn views_need_no_build() {
        let absolute = std::env::current_dir().unwrap().join("views").join("home.chy.rs");
        for p in [Path::new("views/home.chy.rs"), Path::new("lang/en.toml"), Path::new("templates/mail/layout.html"), Path::new("public/app.css"), &absolute] {
            assert!(!needs_build(p), "{}", p.display());
        }
        for p in ["src/views/home.rs", "Cargo.toml"] {
            assert!(needs_build(Path::new(p)), "{p}");
        }
        assert!(relevant(Path::new("views/targets.chy.rs")) && relevant(&absolute));
        assert!(relevant(Path::new("./.env")) && relevant(Path::new("lang")));
        assert!(!relevant(Path::new("./Cargo.lock")) && !relevant(Path::new("app.db")) && !relevant(Path::new(".")));
        assert!(!relevant(Path::new("target/debug/app")) && !relevant(Path::new("views/home.chy.rs~")));
    }
}
