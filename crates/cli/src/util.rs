//! Shared CLI helpers.

use base64::Engine;
use rand::RngCore;
use std::path::Path;
use std::process::Command;

/// CLI result type (errors are human-readable strings).
pub type CliResult<T = ()> = Result<T, String>;

/// The Chyabrung drum as text: a red body with white laces between cream heads.
const DRUM: &str = "\x1b[38;5;223m▐\x1b[97;48;5;160m╳╳\x1b[0;38;5;223m▌\x1b[0m";

/// Print a step.
pub fn step(msg: &str) {
    println!("{DRUM} {msg}");
}

/// Print a success line.
pub fn ok(msg: &str) {
    println!("\x1b[32m✓\x1b[0m {msg}");
}

/// Run a command, inheriting stdio.
pub fn run(cmd: &mut Command) -> CliResult {
    let shown = format!("{cmd:?}");
    let status = cmd.status().map_err(|e| format!("failed to run {shown}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{shown} exited with {status}"))
    }
}

/// Whether a program is on PATH.
pub fn which(program: &str) -> bool {
    let exts: &[&str] = if cfg!(windows) { &["", ".exe", ".cmd"] } else { &[""] };
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| exts.iter().any(|e| d.join(format!("{program}{e}")).is_file())))
        .unwrap_or(false)
}

/// The `[package] name` of the crate in the current directory.
pub fn package_name() -> CliResult<String> {
    let s = std::fs::read_to_string("Cargo.toml").map_err(|_| "no Cargo.toml here — run inside a Chyabrung app".to_string())?;
    let v: toml::Table = s.parse().map_err(|e| format!("Cargo.toml: {e}"))?;
    v.get("package")
        .and_then(|p| p.get("name"))
        .and_then(|n| n.as_str())
        .map(str::to_owned)
        .ok_or_else(|| "Cargo.toml has no [package] name".into())
}

/// The `chyabrung` features an app's `Cargo.toml` turns on (`full` is all of them).
pub fn features(cargo_toml: &str) -> Vec<String> {
    let table: toml::Table = cargo_toml.parse().unwrap_or_default();
    let list = table.get("dependencies").and_then(|d| d.get("chyabrung")).and_then(|c| c.get("features")).and_then(|f| f.as_array());
    let mut out: Vec<String> = list.into_iter().flatten().filter_map(|f| f.as_str().map(str::to_owned)).collect();
    if out.iter().any(|f| f == "full") {
        out.extend(["sqlite", "postgres", "mysql", "redis", "auth", "jobs", "mail", "storage"].map(String::from));
    }
    out
}

/// Cargo settings of production builds: optimize across crates and leave out
/// debug symbols. An app with its own `[profile.release]` keeps that instead.
pub fn release_profile(cargo_toml: &str) -> &'static [(&'static str, &'static str)] {
    let table: toml::Table = cargo_toml.parse().unwrap_or_default();
    if table.get("profile").and_then(|p| p.get("release")).is_some() {
        return &[];
    }
    &[
        ("CARGO_PROFILE_RELEASE_LTO", "thin"),
        ("CARGO_PROFILE_RELEASE_CODEGEN_UNITS", "1"),
        ("CARGO_PROFILE_RELEASE_STRIP", "symbols"),
    ]
}

/// Read `chyabrung.toml` as a table (empty if missing).
pub fn config() -> toml::Table {
    std::fs::read_to_string("chyabrung.toml").ok().and_then(|s| s.parse().ok()).unwrap_or_default()
}

/// Write a file, refusing to overwrite.
pub fn write_new(path: &Path, content: &str) -> CliResult {
    if path.exists() {
        return Err(format!("{} already exists", path.display()));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(path, content).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    let shown = path.strip_prefix(".").unwrap_or(path).display().to_string().replace('\\', "/");
    ok(&format!("created {shown}"));
    Ok(())
}

/// `PostComment` / `post-comment` / `post comment` → `post_comment`.
pub fn snake(s: &str) -> String {
    let mut out = String::new();
    let mut prev_lower = false;
    for c in s.chars() {
        if c.is_uppercase() {
            if prev_lower {
                out.push('_');
            }
            out.extend(c.to_lowercase());
            prev_lower = false;
        } else if c == '-' || c == ' ' || c == '_' {
            if !out.ends_with('_') && !out.is_empty() {
                out.push('_');
            }
            prev_lower = false;
        } else {
            out.push(c);
            prev_lower = c.is_lowercase() || c.is_ascii_digit();
        }
    }
    out
}

/// `post_comment` → `PostComment`.
pub fn pascal(s: &str) -> String {
    snake(s)
        .split('_')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let mut c = p.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        })
        .collect()
}

/// Naive English plural for table names.
pub fn plural(s: &str) -> String {
    if s.ends_with('y') && !s.ends_with("ay") && !s.ends_with("ey") && !s.ends_with("oy") && !s.ends_with("uy") {
        format!("{}ies", &s[..s.len() - 1])
    } else if s.ends_with('s') || s.ends_with('x') || s.ends_with("ch") || s.ends_with("sh") {
        format!("{s}es")
    } else {
        format!("{s}s")
    }
}

/// Now, in UTC, as the names of migrations and releases have it: `20261230164500`.
pub fn timestamp() -> String {
    jiff::Timestamp::now().strftime("%Y%m%d%H%M%S").to_string()
}

/// Generate a random `base64:` key.
pub fn new_key() -> String {
    let mut b = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut b);
    format!("base64:{}", base64::engine::general_purpose::STANDARD.encode(b))
}

/// Set (or replace) `KEY=value` in an env file.
pub fn set_env_var(path: &Path, key: &str, value: &str) -> CliResult {
    let content = std::fs::read_to_string(path).unwrap_or_default();
    let mut found = false;
    let mut lines: Vec<String> = content
        .lines()
        .map(|l| {
            if l.trim_start().starts_with(&format!("{key}=")) {
                found = true;
                format!("{key}={value}")
            } else {
                l.to_string()
            }
        })
        .collect();
    if !found {
        lines.push(format!("{key}={value}"));
    }
    std::fs::write(path, lines.join("\n") + "\n").map_err(|e| e.to_string())
}

/// `chy key:generate`
pub fn key_generate(show: bool) -> CliResult {
    let key = new_key();
    if show {
        println!("{key}");
        return Ok(());
    }
    if is_production() && chyabrung_core::config::env_value("APP_KEY").is_some() {
        return Err("this is production, and APP_KEY is already set. A new key logs everybody out and makes encrypted data unreadable. \
                    If you want that, remove APP_KEY from .env first"
            .into());
    }
    set_env_var(Path::new(".env"), "APP_KEY", &key)?;
    ok("APP_KEY written to .env");
    Ok(())
}

/// Whether the settings of this folder are those of production. Without
/// `APP_ENV` they are not: `chy` runs on the computer of a developer.
pub fn is_production() -> bool {
    use chyabrung_core::config::{env_value, load_dotenv, Environment};
    load_dotenv();
    env_value("APP_ENV").or_else(|| env_value("CHY_ENV")).is_some_and(|v| matches!(Environment::parse(&v), Environment::Production))
}

/// Words that cannot be a name in Rust, not even as `r#self`.
const NEVER_NAMES: &[&str] = &["self", "super", "crate", "_"];
const KEYWORDS: &[&str] = &[
    "abstract", "as", "async", "await", "become", "box", "break", "const", "continue", "do", "dyn", "else", "enum", "extern", "false", "final", "fn",
    "for", "gen", "if", "impl", "in", "let", "loop", "macro", "match", "mod", "move", "mut", "override", "priv", "pub", "ref", "return", "static",
    "struct", "trait", "true", "try", "type", "typeof", "unsafe", "unsized", "use", "virtual", "where", "while", "yield",
];

pub fn is_keyword(name: &str) -> bool {
    KEYWORDS.contains(&name) || NEVER_NAMES.contains(&name)
}

/// The name as Rust code: `r#type` for a field called `type`.
pub fn rust_name(name: &str) -> String {
    if KEYWORDS.contains(&name) {
        format!("r#{name}")
    } else {
        name.to_string()
    }
}

/// Check a name that becomes a file and a module: `file` is it in snake case.
pub fn check_name(name: &str, file: &str) -> CliResult {
    if !file.starts_with(|c: char| c.is_ascii_alphabetic()) || !file.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(format!("`{name}` is not a name for it: start with a letter, and use only letters, digits, `-` and `_`"));
    }
    if is_keyword(file) {
        return Err(format!("`{name}` is a word of the Rust language; choose another name"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_become_modules() {
        for good in ["Post", "blog-post", "User2"] {
            check_name(good, &snake(good)).unwrap();
        }
        for bad in ["", "1st", "../x", "blog/Post", "a.b", "Type", "self"] {
            assert!(check_name(bad, &snake(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn names() {
        assert_eq!(snake("PostComment"), "post_comment");
        assert_eq!(snake("send-welcome email"), "send_welcome_email");
        assert_eq!(snake("HTTPServer2"), "httpserver2");
        assert_eq!(pascal("post_comment"), "PostComment");
        assert_eq!(pascal("PostController"), "PostController");
        assert_eq!(plural("category"), "categories");
        assert_eq!(plural("post"), "posts");
        assert_eq!(plural("box"), "boxes");
    }

    #[test]
    fn cargo_toml_settings() {
        assert_eq!(features("[dependencies]\nchyabrung = { path = \"x\", features = [\"auth\"] }"), ["auth"]);
        assert!(features("[dependencies]\nchyabrung = { version = \"0.2\", features = [\"full\"] }").contains(&"postgres".to_string()));
        assert!(features("[dependencies]\nchyabrung = \"0.2\"").is_empty());
        assert_eq!(release_profile("").len(), 3);
        assert!(release_profile("[profile.release]\nlto = true").is_empty());
    }

    #[test]
    fn env_file() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join(".env");
        std::fs::write(&p, "A=1\nAPP_KEY=old\n").unwrap();
        set_env_var(&p, "APP_KEY", "new").unwrap();
        set_env_var(&p, "B", "2").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "A=1\nAPP_KEY=new\nB=2\n");
        assert!(new_key().starts_with("base64:"));
    }
}
