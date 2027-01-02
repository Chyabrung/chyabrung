//! Shared CLI helpers.

use base64::Engine;
pub use chyabrung_source::table_of;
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

/// Run `cargo add` with these arguments. An app made from a checkout has the
/// `path` of `chyabrung` in its Cargo.toml: Cargo makes it relative, and then
/// can't read it the next time. So Cargo gets the full path, and the app keeps its own.
pub fn cargo_add(args: &[&str]) -> CliResult {
    let read = || std::fs::read_to_string("Cargo.toml").map_err(|e| format!("cannot read Cargo.toml: {e}"));
    let write = |text: &str| std::fs::write("Cargo.toml", text).map_err(|e| format!("cannot write Cargo.toml: {e}"));
    let before = read()?;
    let own = framework_paths(&before);
    let full = own.iter().fold(before.clone(), |text, path| text.replace(&quoted(path), &quoted(&full_path(path))));
    if full != before {
        write(&full)?;
    }
    if let Err(e) = run(Command::new("cargo").arg("add").args(args)) {
        write(&before)?;
        return Err(e);
    }
    let after = read()?;
    let restored = framework_paths(&after).iter().fold(after.clone(), |text, path| {
        match own.iter().find(|o| full_path(o) == full_path(path)) {
            Some(o) => text.replace(&quoted(path), &quoted(o)),
            None => text,
        }
    });
    if restored != after {
        write(&restored)?;
    }
    Ok(())
}

fn quoted(path: &str) -> String {
    format!("\"{path}\"")
}

fn full_path(path: &str) -> String {
    std::fs::canonicalize(path).map_or_else(|_| path.to_string(), |p| slashes(&p))
}

/// A path as `Cargo.toml` has it: with `/`, and without the `\\?\` of Windows.
pub fn slashes(path: &Path) -> String {
    let s = path.to_string_lossy().replace('\\', "/");
    s.strip_prefix("//?/").map(str::to_owned).unwrap_or(s)
}

/// The `path` of `chyabrung` and `chyabrung-testing` in a `Cargo.toml`.
fn framework_paths(cargo_toml: &str) -> Vec<String> {
    let table: toml::Table = cargo_toml.parse().unwrap_or_default();
    let path = |(section, name): (&str, &str)| table.get(section)?.get(name)?.get("path")?.as_str().map(str::to_owned);
    [("dependencies", "chyabrung"), ("dev-dependencies", "chyabrung-testing")].into_iter().filter_map(path).collect()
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
        out.extend(["sqlite", "postgres", "mysql", "redis", "auth", "jobs", "mail", "notifications", "storage"].map(String::from));
    }
    out
}

/// Whether the app's `chyabrung` has this feature, also through another one.
pub fn has_feature(cargo_toml: &str, name: &str) -> bool {
    let through = match name {
        "auth" => "passkeys",
        "jobs" => "jobs-db",
        _ => "full",
    };
    features(cargo_toml).iter().any(|f| f == name || f == through || f == "full")
}

/// Fail outside the folder of an app or a plugin.
pub fn in_app() -> CliResult {
    package_name().map(|_| ())
}

/// The text of a file that is about to be changed; empty when there is none.
/// A file that can't be read is an error, so that nobody writes over it.
pub fn read_or_empty(path: &Path) -> CliResult<String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
            Err(format!("{} is not UTF-8 text, so it was not changed. Save it as UTF-8 and try again", path.display()))
        }
        Err(e) => Err(format!("cannot read {}: {e}", path.display())),
    }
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

/// Now, in UTC, as the names of migrations and releases have it: `20261230164500`.
pub fn timestamp() -> String {
    jiff::Timestamp::now().strftime("%Y%m%d%H%M%S").to_string()
}

/// The time a new migration is named after. It comes after all others in
/// `migrations/`, also when several are made in the same second.
pub fn migration_timestamp() -> String {
    let names = std::fs::read_dir("migrations").into_iter().flatten().flatten().map(|f| f.file_name().to_string_lossy().into_owned());
    after_newest(timestamp(), names)
}

fn after_newest(now: String, names: impl Iterator<Item = String>) -> String {
    let times = names.filter_map(|n| n.get(..14).filter(|t| t.bytes().all(|b| b.is_ascii_digit())).map(str::to_owned));
    let Some(newest) = times.max().filter(|t| *t >= now) else { return now };
    let next = jiff::civil::DateTime::strptime("%Y%m%d%H%M%S", &newest).and_then(|t| t.checked_add(jiff::Span::new().seconds(1)));
    next.map_or(now, |t| t.strftime("%Y%m%d%H%M%S").to_string())
}

/// Generate a random `base64:` key.
pub fn new_key() -> String {
    let mut b = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut b);
    format!("base64:{}", base64::engine::general_purpose::STANDARD.encode(b))
}

/// Ask which of `options` it should be. Enter alone takes the first one.
/// Call it only when stdin is a terminal.
pub fn choose(question: &str, options: &[&str]) -> CliResult<usize> {
    choose_from(&mut std::io::stdin().lock(), question, options)
}

fn choose_from(input: &mut impl std::io::BufRead, question: &str, options: &[&str]) -> CliResult<usize> {
    use std::io::Write;
    println!("\n{question}\n");
    for (i, option) in options.iter().enumerate() {
        println!("  {}) {option}", i + 1);
    }
    println!();
    loop {
        print!("Type a number from 1 to {} [1]: ", options.len());
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        if input.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
            return Err("nothing was chosen, and nothing was changed".into());
        }
        match line.trim() {
            "" => return Ok(0),
            answer => match answer.parse::<usize>() {
                Ok(n) if (1..=options.len()).contains(&n) => return Ok(n - 1),
                _ => println!("`{answer}` is not one of them."),
            },
        }
    }
}

/// Set (or replace) `KEY=value` in an env file.
pub fn set_env_var(path: &Path, key: &str, value: &str) -> CliResult {
    let content = read_or_empty(path)?;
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
    if !Path::new(".env").exists() && !Path::new("Cargo.toml").exists() {
        return Err("no .env and no Cargo.toml here: run `chy key:generate` inside a Chyabrung app, or print a key with `--show`".into());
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
    fn asks_until_it_is_an_answer() {
        let ask = |typed: &str| choose_from(&mut typed.as_bytes(), "Which?", &["a", "b"]);
        assert_eq!((ask("\n"), ask("2\r\n"), ask("3\nb\n 1 \n")), (Ok(0), Ok(1), Ok(0)));
        assert!(ask("").unwrap_err().contains("nothing was changed"));
    }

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
        assert_eq!(table_of("Category"), "categories");
        assert_eq!(table_of("BlogPost"), "blog_posts");
        assert_eq!(table_of("Box"), "boxes");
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
        std::fs::write(&p, b"SECRET=caf\xe9\n").unwrap();
        assert!(set_env_var(&p, "APP_KEY", "new").unwrap_err().contains("not UTF-8"));
        assert_eq!(std::fs::read(&p).unwrap(), b"SECRET=caf\xe9\n", "the file stays as it was");
    }

    #[test]
    fn features_of_the_app_and_not_of_its_tests() {
        let app = |on: &str| format!("[dependencies]\nchyabrung = {{ version = \"0.4\", features = [{on}] }}\n[dev-dependencies]\nchyabrung-testing = {{ version = \"0.4\", features = [\"db\", \"auth\"] }}\n");
        assert!(!has_feature(&app("\"postgres\""), "auth"));
        for on in ["\"auth\"", "\"passkeys\"", "\"full\""] {
            assert!(has_feature(&app(on), "auth"), "{on}");
        }
        assert!(has_feature(&app("\"jobs-db\""), "jobs") && !has_feature(&app("\"mail\""), "jobs"));
    }

    #[test]
    fn migrations_keep_their_order() {
        let after = |names: &[&str]| after_newest("20270102120000".into(), names.iter().map(|n| n.to_string()));
        assert_eq!(after(&[]), "20270102120000");
        assert_eq!(after(&["20260101000000_create_users_table.rs", ".gitkeep"]), "20270102120000");
        assert_eq!(after(&["20270102120000_create_posts_table.rs"]), "20270102120001");
        assert_eq!(after(&["20270102120059_a.rs", "20270102120000_b.rs"]), "20270102120100");
    }
}
