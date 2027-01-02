//! `chy optimize`: what could make the app faster or smaller. It reads the
//! source and what `chy dev` noticed, and changes nothing.

use crate::doctor::{plural, Level, Report};
use crate::source::{self, Source};
use crate::util::CliResult;
use chyabrung_core::performance::Saved;
use std::path::{Path, PathBuf};

/// Pictures above this size are worth a look.
const LARGE_IMAGE: u64 = 300 * 1024;

/// Where the running app notes slow queries (see `chy dev`).
pub fn findings_file() -> PathBuf {
    Path::new(&crate::build::target_dir()).join("chy").join("findings.jsonl")
}

/// `chy optimize`
pub fn run() -> CliResult {
    crate::util::package_name()?;
    let mut r = Report::default();
    let src = source::read("src");
    let mut everywhere = source::read("tests");
    everywhere.extend(source::read("examples"));
    everywhere.extend(source::read("migrations"));
    everywhere.extend(std::fs::read_to_string("build.rs").ok().and_then(|code| Source::parse("build.rs", &code)));

    r.section("Queries");
    queries(&mut r, &src);
    r.section("Indexes");
    indexes(&mut r, &src);
    r.section("Handlers");
    handlers(&mut r, &src, &everywhere);
    r.section("Dependencies");
    let manifest = std::fs::read_to_string("Cargo.toml").map_err(|e| format!("cannot read Cargo.toml: {e}"))?;
    let manifest: toml::Table = manifest.parse().map_err(|e| format!("invalid Cargo.toml: {e}"))?;
    let all: Vec<&Source> = src.iter().chain(&everywhere).collect();
    dependencies(&mut r, &manifest, &all, &settings_text());
    r.section("Files");
    pictures(&mut r);

    println!();
    match r.warns {
        0 => println!("\x1b[32mNothing to improve.\x1b[0m"),
        n => println!("\x1b[33m{n} suggestion{}.\x1b[0m Nothing was changed.", plural(n)),
    }
    Ok(())
}

fn queries(r: &mut Report, src: &[Source]) {
    let before = r.warns;
    let models = source::models(src);
    for s in src {
        for q in source::loop_queries(s, &models) {
            r.line(Level::Warn, &format!("{}:{}", s.path, q.line), format!("a query runs in a loop; {}", q.fix));
        }
    }
    let noticed = std::fs::read_to_string(findings_file()).unwrap_or_default();
    for saved in noticed.lines().filter_map(|l| serde_json::from_str::<Saved>(l).ok()) {
        let at = saved.finding.at.map(|at| format!(" ({at})")).unwrap_or_default();
        r.line(Level::Warn, &format!("{}{at}", saved.page), format!("{}; {}", saved.finding.problem, saved.finding.fix));
    }
    if r.warns == before {
        r.line(Level::Ok, "no query runs in a loop", "");
    }
    if noticed.is_empty() {
        r.line(Level::Skip, "pages", "run `chy dev` and open a few: slow and repeated queries are then listed here");
    }
}

fn indexes(r: &mut Report, src: &[Source]) {
    let mut columns = source::migration_columns();
    for extension in ["rs", "sql"] {
        for file in source::files(Path::new("migrations"), extension) {
            source::read_sql_indexes(&std::fs::read_to_string(file).unwrap_or_default(), &mut columns);
        }
    }
    let missing = source::missing_indexes(&source::models(src), &columns);
    if missing.is_empty() {
        r.line(Level::Ok, "every relation column has an index", "");
    }
    for (table, column) in missing {
        r.line(
            Level::Warn,
            &format!("{table}.{column}"),
            format!("relations search this column, but it has no index; in a new migration: schema.alter(\"{table}\", |table| table.index_on(&[\"{column}\"]))"),
        );
    }
}

fn handlers(r: &mut Report, src: &[Source], everywhere: &[Source]) {
    let unused = source::unused_handlers(src);
    // A test can call a handler directly, but then visitors still cannot.
    let tested = |name: &str| everywhere.iter().any(|s| name.rsplit("::").next().is_some_and(|n| s.mentions(n)));
    if unused.is_empty() {
        r.line(Level::Ok, "every handler in src/controllers/ has a route", "");
    }
    for h in unused {
        let hint = if tested(&h.name) { "only tests use it" } else { "nothing uses it" };
        r.line(Level::Warn, &format!("{}:{}", h.path, h.line), format!("{} has no route ({hint}); add one or remove it", h.name));
    }
}

// ---- dependencies ------------------------------------------------------------------

/// Words that show a feature of the `chyabrung` crate is used.
const FEATURES: &[(&str, &[&str])] = &[
    (
        "auth",
        &[
            "auth", "authenticate", "csrf", "password", "require_auth", "require_permission", "require_role", "sessions", "Access", "Auth", "Authorizable",
            "AuthorizeVisitor", "CsrfToken", "Identity", "Jwt", "Key", "Roles", "Session", "policy", "TwoFactor", "two_factor", "ApiToken",
        ],
    ),
    ("passkeys", &["passkeys", "Passkey"]),
    ("jobs", &["jobs", "Job", "JobContext", "Queue", "Worker"]),
    ("jobs-db", &["jobs", "Job", "JobContext", "Queue", "Worker"]),
    ("mail", &["mail", "Mail", "Mailable", "Mailer", "MailMessage", "Attachment"]),
    ("notifications", &["notification", "Notification", "Notifiable"]),
    ("storage", &["storage", "Storage", "StorageApp", "StoreUpload"]),
    ("http-client", &["client"]),
    ("tenancy", &["tenancy", "Tenant", "tenant_guard"]),
    ("graphql", &["graphql", "GraphQL"]),
    ("services", &["service", "Service", "Messages"]),
    ("grpc", &["Grpc"]),
];

/// Features that settings choose, with the word to look for in them.
const DRIVERS: &[(&str, &str)] = &[("sqlite", "sqlite"), ("postgres", "postgres"), ("mysql", "mysql"), ("redis", "redis"), ("nats", "nats"), ("mqtt", "mqtt"), ("rabbitmq", "amqp"), ("kafka", "kafka")];

/// The settings files and the views in one text.
fn settings_text() -> String {
    let mut files: Vec<PathBuf> = std::fs::read_dir(".").into_iter().flatten().flatten().map(|e| e.path()).collect();
    files.retain(|f| {
        let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        name.starts_with(".env") || matches!(name.as_str(), "chyabrung.toml" | "docker-compose.yml" | "compose.yml")
    });
    files.extend(source::files(Path::new("views"), "rs"));
    files.iter().filter_map(|f| std::fs::read_to_string(f).ok()).collect::<Vec<_>>().join("\n").to_lowercase()
}

/// What `Cargo.toml` asks for and the app does not use: `(name, advice)`.
fn unused_dependencies(manifest: &toml::Table, sources: &[&Source], settings: &str) -> Vec<(String, String)> {
    let mentions = |word: &str| sources.iter().any(|s| s.mentions(word));
    let mut out = Vec::new();
    for table in ["dependencies", "dev-dependencies"] {
        for (name, value) in manifest.get(table).and_then(|t| t.as_table()).into_iter().flatten() {
            if name == "chyabrung" {
                let features = value.get("features").and_then(|f| f.as_array()).into_iter().flatten().filter_map(|f| f.as_str());
                for feature in features {
                    let used = if feature == "images" {
                        settings.contains("image(")
                    } else if let Some((_, word)) = DRIVERS.iter().find(|(f, _)| *f == feature) {
                        // Without settings to read, nobody knows which driver runs.
                        !settings.contains("database_url") || settings.contains(word) || sources.iter().any(|s| s.tokens.iter().any(|t| t.to_lowercase().contains(word)))
                    } else {
                        FEATURES.iter().find(|(f, _)| *f == feature).is_none_or(|(_, words)| words.iter().any(|w| mentions(w)))
                    };
                    if !used {
                        out.push((format!("chyabrung feature `{feature}`"), "not used; remove it from Cargo.toml for faster builds and a smaller app".into()));
                    }
                }
                continue;
            }
            let used = mentions(&name.replace('-', "_"))
                // `#[derive(Serialize)]` needs serde without naming it, and
                // `json!` and `#[chyabrung::test]` do the same.
                || (name == "serde" && (mentions("Serialize") || mentions("Deserialize") || mentions("model")))
                || (name == "serde_json" && mentions("json"))
                || name == "tokio";
            if !used {
                out.push((name.clone(), format!("not used; remove it: cargo remove {}{name}", if table == "dependencies" { "" } else { "--dev " })));
            }
        }
    }
    out
}

fn dependencies(r: &mut Report, manifest: &toml::Table, sources: &[&Source], settings: &str) {
    let unused = unused_dependencies(manifest, sources, settings);
    if unused.is_empty() {
        r.line(Level::Ok, "every dependency is used", "");
    }
    for (name, advice) in unused {
        r.line(Level::Warn, &name, advice);
    }
}

fn pictures(r: &mut Report) {
    let mut found = false;
    for extension in ["png", "jpg", "jpeg", "webp", "gif"] {
        for file in source::files(Path::new("public"), extension) {
            let size = std::fs::metadata(&file).map_or(0, |m| m.len());
            if size > LARGE_IMAGE {
                found = true;
                let path = file.to_string_lossy().replace('\\', "/");
                let url = path.replacen("public/", "/assets/", 1);
                let advice = match extension {
                    "gif" => "a video is much smaller than an animated picture".to_string(),
                    _ => format!("in views, send each screen the size it needs: `chy add images`, then {{{{ image(\"{url}\", alt=\"..\") }}}}"),
                };
                r.line(Level::Warn, &path, format!("{} KB; {advice}", size / 1024));
            }
        }
    }
    if !found {
        r.line(Level::Ok, "no large pictures in public/", "");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_unused_dependencies() {
        let manifest: toml::Table = r#"
            [dependencies]
            chyabrung = { version = "1", features = ["sqlite", "redis", "mail", "auth", "images"] }
            serde = "1"
            uuid = "1"
            some-crate = "1"
            tokio = "1"
        "#
        .parse()
        .unwrap();
        let s = Source::parse("src/lib.rs", "use some_crate::x; #[derive(Serialize)] struct A; fn f() { sessions(key); }").unwrap();
        let found: Vec<String> = unused_dependencies(&manifest, &[&s], "database_url=sqlite://app.db").into_iter().map(|(n, _)| n).collect();
        assert_eq!(found, ["chyabrung feature `redis`", "chyabrung feature `mail`", "chyabrung feature `images`", "uuid"]);
        assert!(!unused_dependencies(&manifest, &[&s], "").iter().any(|(n, _)| n.contains("redis")));
    }

    /// A feature someone adds to the framework should be known here.
    #[test]
    fn knows_every_framework_feature() {
        let manifest: toml::Table = include_str!("../../framework/Cargo.toml").parse().unwrap();
        for feature in manifest["features"].as_table().unwrap().keys() {
            let known = FEATURES.iter().any(|(f, _)| f == feature) || DRIVERS.iter().any(|(f, _)| f == feature);
            assert!(known || ["default", "macros", "db", "full", "images"].contains(&feature.as_str()), "{feature}");
        }
    }
}
