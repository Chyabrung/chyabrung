//! `chy inspect`: what the app is made of, read from its files (nothing is built).

use crate::util::{features, package_name, CliResult};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// Every file under `dir` whose name ends with `ext`, sorted.
fn files(dir: &Path, ext: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for path in std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()) {
        if path.is_dir() {
            out.extend(files(&path, ext));
        } else if path.to_string_lossy().ends_with(ext) {
            out.push(path);
        }
    }
    out.sort();
    out
}

/// The name declared on `line` when it starts with `keyword`: `pub struct Post {` → `Post`.
fn declared<'a>(line: &'a str, keyword: &str) -> Option<&'a str> {
    let rest = line.trim_start().strip_prefix(keyword)?;
    rest.split(|c: char| !c.is_alphanumeric() && c != '_').next().filter(|n| !n.is_empty())
}

/// Names declared with one of `keywords` in the Rust files of `dir`.
fn declarations(dir: &str, keywords: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    for file in files(Path::new(dir), ".rs") {
        let src = std::fs::read_to_string(&file).unwrap_or_default();
        out.extend(src.lines().filter_map(|l| keywords.iter().find_map(|k| declared(l, k))).map(str::to_owned));
    }
    out
}

/// Types marked `#[<attribute>]` in Rust source, such as `#[model]` structs and `#[controller]` impls.
fn marked(src: &str, attribute: &str) -> Vec<String> {
    let (plain, with_options) = (format!("#[{attribute}]"), format!("#[{attribute}("));
    let mut marked = false;
    let mut out = Vec::new();
    for line in src.lines().map(str::trim_start) {
        if line.starts_with(&plain) || line.starts_with(&with_options) {
            marked = true;
        } else if let Some(name) = ["pub struct ", "struct ", "impl "].iter().find_map(|k| declared(line, k)).filter(|_| marked) {
            out.push(name.to_owned());
            marked = false;
        }
    }
    out
}

fn marked_in_app(attribute: &str) -> Vec<String> {
    files(Path::new("src"), ".rs").iter().flat_map(|f| marked(&std::fs::read_to_string(f).unwrap_or_default(), attribute)).collect()
}

/// Paths under `dir` without the folder and the extension, `/` between folders.
fn paths(dir: &str, ext: &str) -> Vec<String> {
    files(Path::new(dir), ext)
        .iter()
        .filter_map(|p| p.strip_prefix(dir).ok())
        .map(|p| p.to_string_lossy().replace('\\', "/").trim_end_matches(ext).to_string())
        .collect()
}

/// The parts of the app, in the order they are shown.
fn parts() -> Vec<(&'static str, Vec<String>)> {
    let structs = |dir: &str| declarations(dir, &["pub struct "]);
    vec![
        ("models", marked_in_app("model")),
        ("controllers", marked_in_app("controller")),
        ("requests", structs("src/requests")),
        ("responses", structs("src/responses")),
        ("services", structs("src/services")),
        ("policies", structs("src/policies")),
        ("middleware", declarations("src/middleware", &["pub async fn ", "pub fn ", "pub struct "])),
        ("jobs", structs("src/jobs")),
        ("mail", structs("src/mail")),
        ("views", paths("views", ".chy.rs")),
        ("languages", paths("lang", ".toml")),
        ("migrations", paths("migrations", ".rs")),
        ("seeders", paths("database/seeds", ".sql")),
        ("tests", paths("tests", ".rs")),
    ]
}

/// The version of the `chyabrung` dependency as written in `Cargo.toml`.
fn framework_version(cargo_toml: &str) -> String {
    let table: toml::Table = cargo_toml.parse().unwrap_or_default();
    let Some(dep) = table.get("dependencies").and_then(|d| d.get("chyabrung")) else { return "not a dependency".into() };
    let field = |name: &str| dep.get(name).and_then(|v| v.as_str());
    match (dep.as_str().or_else(|| field("version")), field("path")) {
        (Some(version), _) => version.to_string(),
        (None, Some(path)) => format!("local checkout at {path}"),
        (None, None) => "from the workspace".into(),
    }
}

/// `chy inspect`
pub fn run(as_json: bool) -> CliResult {
    let name = package_name()?;
    let cargo_toml = std::fs::read_to_string("Cargo.toml").unwrap_or_default();
    chyabrung_core::config::load_dotenv();
    let env = std::env::var("APP_ENV").unwrap_or_else(|_| "development".into());
    let database = crate::db::database_url().ok().map(|u| crate::doctor::redact(&u));
    let port = crate::upgrade::app_port();
    let version = framework_version(&cargo_toml);
    let features = features(&cargo_toml);
    let parts = parts();

    if as_json {
        let mut out = json!({
            "name": name, "chyabrung": version, "features": features,
            "environment": env, "port": port, "database": database,
        });
        for (part, names) in parts {
            out[part] = Value::from(names);
        }
        println!("{}", serde_json::to_string_pretty(&out).map_err(|e| e.to_string())?);
        return Ok(());
    }

    let line = |label: &str, value: &str| println!("  {label:<12} {value}");
    println!("\n\x1b[1m{name}\x1b[0m");
    line("chyabrung", &version);
    line("features", &if features.is_empty() { "none".into() } else { features.join(", ") });
    line("environment", &env);
    line("port", &port.to_string());
    line("database", database.as_deref().unwrap_or("not configured"));
    println!("\n\x1b[1mCode\x1b[0m");
    for (part, names) in parts.iter().filter(|(_, names)| !names.is_empty()) {
        println!("  {part:<12} {:>3}  \x1b[2m{}\x1b[0m", names.len(), names.join(", "));
    }
    println!("\n  `chy routes` lists the URLs, `chy doctor` checks the setup");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_names() {
        assert_eq!(declared("pub struct Post {", "pub struct "), Some("Post"));
        assert_eq!(declared("pub struct Home;", "pub struct "), Some("Home"));
        assert_eq!(declared("struct Home;", "pub struct "), None);
        let src = "#[model(guarded = [\"role\"])]\n#[derive(Debug)]\npub struct User {\n}\npub struct Input {}\n#[model]\nstruct Post {}\n";
        assert_eq!(marked(src, "model"), ["User", "Post"]);
        assert_eq!(marked("pub struct Token {}\npub struct Home;\n#[controller]\nimpl Home {}", "controller"), ["Home"]);
    }

    #[test]
    fn reads_the_framework_version() {
        assert_eq!(framework_version("[dependencies]\nchyabrung = \"0.2\""), "0.2");
        assert_eq!(framework_version("[dependencies]\nchyabrung = { version = \"0.2\", features = [] }"), "0.2");
        assert_eq!(framework_version("[dependencies]\nchyabrung = { path = \"../x\" }"), "local checkout at ../x");
        assert_eq!(framework_version("[dependencies]\nchyabrung = { workspace = true }"), "from the workspace");
        assert_eq!(framework_version(""), "not a dependency");
    }
}
