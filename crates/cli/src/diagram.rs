//! `chy diagram`: starts `chy-diagram`, a program of its own that
//! `chy add diagram` installs.

use crate::util::CliResult;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Next to this `chy`, where `cargo install` puts both, or else on PATH.
pub fn program() -> Option<PathBuf> {
    let name = format!("chy-diagram{}", std::env::consts::EXE_SUFFIX);
    let beside = std::env::current_exe().ok().and_then(|chy| Some(chy.parent()?.join(&name)));
    beside.filter(|p| p.is_file()).or_else(|| crate::util::which("chy-diagram").then(|| Path::new(&name).to_path_buf()))
}

/// `chy diagram er --out docs`: it reads the words after `diagram` itself.
pub fn run(args: &[String]) -> CliResult {
    let program = program().ok_or("diagrams are not installed. Run `chy add diagram` once, then try again")?;
    // For `chy diagram routes`, which asks this `chy` for the routes.
    let chy = std::env::current_exe().unwrap_or_else(|_| "chy".into());
    let status = Command::new(program).args(args).env("CHY_PROGRAM", chy).status().map_err(|e| format!("cannot start chy-diagram: {e}"))?;
    if !status.success() {
        // It has said what is wrong.
        std::process::exit(status.code().unwrap_or(1));
    }
    Ok(())
}
