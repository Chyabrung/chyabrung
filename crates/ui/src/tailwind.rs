//! Tailwind CSS integration.
//!
//! Chyabrung uses the standalone Tailwind CLI (no Node.js required). It looks for
//! `tailwindcss` on `PATH`, then `./bin/tailwindcss`, then `npx @tailwindcss/cli` when
//! `tailwindcss` is installed in `node_modules`. The default input is `style/app.css` and the
//! output `public/app.css`, which the [`Document`](crate::Document) links automatically.

use chyabrung_core::{Error, Result};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Default input stylesheet.
pub const DEFAULT_INPUT: &str = "style/app.css";
/// Default output stylesheet.
pub const DEFAULT_OUTPUT: &str = "public/app.css";

/// A starter `style/app.css` for Tailwind v4.
pub const STARTER_CSS: &str = "@import \"tailwindcss\";\n@source \"../app\";\n@source \"../src\";\n";

fn find_cli() -> Option<(PathBuf, Vec<String>)> {
    let exe = if cfg!(windows) { "tailwindcss.exe" } else { "tailwindcss" };
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let p = dir.join(exe);
            if p.is_file() {
                return Some((p, vec![]));
            }
        }
    }
    let local = Path::new("bin").join(exe);
    if local.is_file() {
        return Some((local, vec![]));
    }
    let npx = if cfg!(windows) { "npx.cmd" } else { "npx" };
    if !Path::new("node_modules/tailwindcss").is_dir() {
        return None;
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            if dir.join(npx).is_file() {
                return Some((PathBuf::from(npx), vec!["@tailwindcss/cli".into()]));
            }
        }
    }
    None
}

/// Whether a Tailwind CLI is available.
pub fn available() -> bool {
    find_cli().is_some()
}

/// Build CSS once. Returns `Ok(false)` if no input file exists.
pub fn build(input: &str, output: &str, minify: bool) -> Result<bool> {
    if !Path::new(input).exists() {
        return Ok(false);
    }
    let (cli, mut args) = find_cli().ok_or_else(|| {
        Error::internal(
            "Tailwind CLI not found. Download the standalone binary from https://github.com/tailwindlabs/tailwindcss/releases into ./bin/tailwindcss or install Node.js",
        )
    })?;
    args.extend(["-i".into(), input.into(), "-o".into(), output.into()]);
    if minify {
        args.push("--minify".into());
    }
    if let Some(parent) = Path::new(output).parent() {
        std::fs::create_dir_all(parent)?;
    }
    let status = Command::new(&cli)
        .args(&args)
        .status()
        .map_err(|e| Error::internal(format!("Failed to run {}: {e}", cli.display())))?;
    if !status.success() {
        return Err(Error::internal(format!("Tailwind exited with {status}")));
    }
    Ok(true)
}

/// Spawn Tailwind in watch mode (used by `chy dev`).
pub fn watch(input: &str, output: &str) -> Result<Option<std::process::Child>> {
    if !Path::new(input).exists() {
        return Ok(None);
    }
    let Some((cli, mut args)) = find_cli() else {
        tracing::warn!("Tailwind CLI not found; CSS will not be rebuilt");
        return Ok(None);
    };
    args.extend(["-i".into(), input.into(), "-o".into(), output.into(), "--watch".into()]);
    Command::new(&cli)
        .args(&args)
        .spawn()
        .map(Some)
        .map_err(|e| Error::internal(format!("Failed to start Tailwind: {e}")))
}
