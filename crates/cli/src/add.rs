//! `chy add`: turn on Chyabrung features in the current app's `Cargo.toml`.

use crate::util::{ok, run, step, CliResult};
use std::process::Command;

/// A feature `chy add` understands.
struct Feature {
    name: &'static str,
    about: &'static str,
}

const FEATURES: &[Feature] = &[
    Feature { name: "sqlite", about: "database layer with the SQLite driver" },
    Feature { name: "postgres", about: "database layer with the PostgreSQL driver" },
    Feature { name: "mysql", about: "database layer with the MySQL driver" },
    Feature { name: "redis", about: "Redis cache (and Redis job queue with jobs)" },
    Feature { name: "auth", about: "sessions, JWT, Argon2, guards, CSRF, OAuth" },
    Feature { name: "jobs", about: "in-memory background queues and the cron scheduler" },
    Feature { name: "jobs-db", about: "background queues stored in the database" },
    Feature { name: "mail", about: "email: src/mail/, templates/mail/ and the MAIL_* settings" },
    Feature { name: "storage", about: "local, S3 and Cloudflare R2 file storage" },
    Feature { name: "tenancy", about: "subdomain multi-tenancy" },
    Feature { name: "full", about: "everything above" },
];

/// Print the features `chy add` accepts.
pub fn list() -> CliResult {
    println!("Features you can add with `chy add <feature>...`:\n");
    for f in FEATURES {
        println!("  {:<10} {}", f.name, f.about);
    }
    println!("  {:<10} test helpers (added as a dev-dependency)", "testing");
    Ok(())
}

/// Enable `features` on the `chyabrung` dependency and add what they need.
pub fn run_add(features: &[String]) -> CliResult {
    if features.is_empty() {
        return list();
    }
    let mut chy_features = Vec::new();
    let mut testing = false;
    for name in features {
        let name = name.trim().to_lowercase();
        if name == "testing" {
            testing = true;
            continue;
        }
        let f = FEATURES
            .iter()
            .find(|f| f.name == name)
            .ok_or_else(|| format!("unknown feature `{name}` — run `chy add --list` to see them all"))?;
        if !chy_features.contains(&f.name) {
            chy_features.push(f.name);
        }
    }

    if !std::path::Path::new("Cargo.toml").is_file() {
        return Err("no Cargo.toml here — run `chy add` inside a Chyabrung app".into());
    }

    if !chy_features.is_empty() {
        let list = chy_features.join(",");
        step(&format!("enabling chyabrung features: {list}"));
        run(Command::new("cargo").args(["add", "chyabrung", "--features", &list]))?;
    }
    if chy_features.iter().any(|f| *f == "mail" || *f == "full") {
        step("adding src/mail/, templates/mail/layout.html and the MAIL_* settings");
        crate::make::setup_mail()?;
    }
    if testing {
        step("adding chyabrung-testing as a dev-dependency");
        run(Command::new("cargo").args(["add", "--dev", "chyabrung-testing"]))?;
    }
    ok("Cargo.toml updated — the new crates download on your next build");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_framework_feature_is_listed() {
        let manifest = include_str!("../../framework/Cargo.toml");
        let table: toml::Table = manifest.parse().unwrap();
        let declared = table["features"].as_table().unwrap();
        for f in FEATURES {
            assert!(declared.contains_key(f.name), "`{}` is not a chyabrung feature", f.name);
        }
    }

    #[test]
    fn rejects_unknown_features() {
        // Names are validated before anything touches Cargo.toml.
        let err = run_add(&["nope".into()]).unwrap_err();
        assert!(err.contains("unknown feature"));
    }
}
