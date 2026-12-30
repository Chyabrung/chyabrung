//! `chy build`: release binary + minified CSS + Rust scripts + optional static export.

use crate::util::{ok, run as exec, step, which, CliResult};
use std::path::Path;
use std::process::Command;

fn build_css() -> CliResult {
    if !Path::new("style/app.css").exists() {
        return Ok(());
    }
    step("building CSS (Tailwind, minified)");
    let (exe, mut args): (String, Vec<String>) = if which("tailwindcss") {
        ("tailwindcss".into(), vec![])
    } else if Path::new("bin/tailwindcss").exists() || Path::new("bin/tailwindcss.exe").exists() {
        ((if cfg!(windows) { "bin/tailwindcss.exe" } else { "bin/tailwindcss" }).into(), vec![])
    } else if which("npx") && Path::new("node_modules/tailwindcss").is_dir() {
        ((if cfg!(windows) { "npx.cmd" } else { "npx" }).into(), vec!["@tailwindcss/cli".into()])
    } else {
        eprintln!("  skipped: Tailwind CLI not found. Download the standalone binary from https://github.com/tailwindlabs/tailwindcss/releases to ./bin/tailwindcss (or `npm i -D tailwindcss @tailwindcss/cli`)");
        return Ok(());
    };
    args.extend(["-i", "style/app.css", "-o", "public/app.css", "--minify"].map(String::from));
    match exec(Command::new(exe).args(args)) {
        Ok(()) => ok("public/app.css"),
        Err(e) => eprintln!("  warning: CSS build failed ({e}); continuing without fresh CSS"),
    }
    Ok(())
}

/// Cargo's target directory (handles workspaces and `CARGO_TARGET_DIR`).
pub(crate) fn target_dir() -> String {
    Command::new("cargo")
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .output()
        .ok()
        .and_then(|o| serde_json::from_slice::<serde_json::Value>(&o.stdout).ok())
        .and_then(|v| v["target_directory"].as_str().map(|s| s.replace('\\', "/")))
        .unwrap_or_else(|| "target".into())
}

/// Build what the browser loads: minified CSS and the views' Rust scripts, compressed.
pub(crate) fn assets() -> CliResult {
    build_css()?;
    crate::react::build(true)?;
    crate::scripts::build(true)?;
    crate::assets::build()
}

/// `chy build`
fn run_build(static_site: bool) -> CliResult {
    assets()?;
    step("building release binary");
    let exe = crate::dev::cargo_build(crate::dev::Profile::Release, None)?;
    ok(&format!("{}", exe.display()));
    if static_site {
        step("exporting static site to dist/site");
        exec(Command::new(&exe).args(["--export", "dist/site"]).env("APP_ENV", "production"))?;
        if Path::new("public").is_dir() {
            copy_dir(Path::new("public"), &Path::new("dist/site").join("assets"))?;
        }
        ok("dist/site");
    }
    Ok(())
}

/// Entry point.
pub fn run(static_site: bool, only_scripts: bool) -> CliResult {
    crate::util::package_name()?;
    if only_scripts {
        crate::react::build(true)?;
        crate::scripts::build(true)?;
        return crate::assets::build();
    }
    run_build(static_site)
}

fn copy_dir(from: &Path, to: &Path) -> CliResult {
    std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
    for e in std::fs::read_dir(from).map_err(|e| e.to_string())?.flatten() {
        let p = e.path();
        let dest = to.join(e.file_name());
        if p.is_dir() {
            copy_dir(&p, &dest)?;
        } else {
            std::fs::copy(&p, &dest).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}
