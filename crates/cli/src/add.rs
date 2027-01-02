//! `chy add`: turn on Chyabrung features in the current app's `Cargo.toml`.

use crate::tenancy::By;
use crate::util::{cargo_add, ok, run, step, CliResult};
use std::process::Command;

/// A feature `chy add` understands.
struct Feature {
    name: &'static str,
    about: &'static str,
}

/// What only adds files: `(name, about)`.
const FILES: &[(&str, &str)] = &[
    ("ui", "components for views in views/components/ui.chy.rs, and dark mode"),
    ("react", "React components in views: views/react/ and {{ react(\"Counter\") }}"),
    ("pwa", "makes the app installable, with a page for no connection"),
    ("seo", "tags for search engines and link previews, sitemap.xml and robots.txt"),
];

/// Programs of their own, for the computer and not for one app: `(name, about, crate)`.
const TOOLS: &[(&str, &str, &str)] = &[("diagram", "your app as a picture: `chy diagram er` shows its tables", "chyabrung-diagram")];

const FEATURES: &[Feature] = &[
    Feature { name: "postgres", about: "database layer with the PostgreSQL driver" },
    Feature { name: "mysql", about: "database layer with the MySQL driver" },
    Feature { name: "sqlite", about: "database layer with the SQLite driver" },
    Feature { name: "redis", about: "Redis cache (and Redis job queue with jobs), live updates across servers" },
    Feature { name: "auth", about: "sessions, JWT, Argon2, guards, CSRF, OAuth" },
    Feature { name: "passkeys", about: "login with a fingerprint or face; `chy make:passkeys` adds the pages too" },
    Feature { name: "jobs", about: "in-memory background queues" },
    Feature { name: "jobs-db", about: "background queues stored in the database" },
    Feature { name: "mail", about: "email: src/mail/, templates/mail/ and the MAIL_* settings" },
    Feature { name: "notifications", about: "tell users something, by email and on your site; `chy make:notification` makes one" },
    Feature { name: "storage", about: "file storage on disk, S3 and Cloudflare R2: src/config/filesystems.rs" },
    Feature { name: "http-client", about: "requests to other services and APIs" },
    Feature { name: "images", about: "pictures in several sizes: {{ image(\"/assets/cat.jpg\", alt=\"A cat\") }} in views" },
    Feature { name: "graphql", about: "a GraphQL API: route.graphql(\"/graphql\", GraphQL::new(Query))" },
    Feature { name: "tenancy", about: "many customers in one app, each on its own subdomain; asks how to keep their data apart" },
    Feature { name: "services", about: "messages between services: src/messages.rs with `chy make:messages`" },
    Feature { name: "nats", about: "messages between services over NATS" },
    Feature { name: "mqtt", about: "devices over MQTT: topics, live pages and a broker; also messages between services" },
    Feature { name: "rabbitmq", about: "messages between services over RabbitMQ" },
    Feature { name: "kafka", about: "messages between services over Kafka (needs Rust 1.95)" },
    Feature { name: "grpc", about: "questions between services over gRPC, from a .proto file" },
    Feature { name: "full", about: "everything above but nats, mqtt, rabbitmq, kafka and grpc" },
];

/// Print the features `chy add` accepts.
pub fn list() -> CliResult {
    println!("Features you can add with `chy add <feature>...`:\n");
    for f in FEATURES {
        println!("  {:<13} {}", f.name, f.about);
    }
    for (name, about) in FILES {
        println!("  {name:<13} {about}");
    }
    for (name, about, _) in TOOLS {
        println!("  {name:<13} {about} (installed once, for all your apps)");
    }
    println!("  {:<13} test helpers (added as a dev-dependency)", "testing");
    Ok(())
}

/// Enable `features` on the `chyabrung` dependency and add what they need.
pub fn run_add(features: &[String], by: Option<By>) -> CliResult {
    if features.is_empty() {
        return list();
    }
    let mut chy_features = Vec::new();
    let mut testing = false;
    let mut files = Vec::new();
    let mut tools = Vec::new();
    for name in features {
        let name = name.trim().to_lowercase();
        if name == "testing" {
            testing = true;
            continue;
        }
        if FILES.iter().any(|(f, _)| *f == name) {
            files.push(name);
            continue;
        }
        if let Some(tool) = TOOLS.iter().find(|(t, ..)| *t == name) {
            if !tools.contains(&tool.2) {
                tools.push(tool.2);
            }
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

    let for_app = testing || !chy_features.is_empty() || !files.is_empty();
    if for_app && !std::path::Path::new("Cargo.toml").is_file() {
        return Err("no Cargo.toml here — run `chy add` inside a Chyabrung app".into());
    }

    let tenants = match (chy_features.contains(&"tenancy"), by) {
        (true, by) => crate::tenancy::ask(by, &chy_features)?,
        (false, None) => None,
        (false, Some(_)) => return Err("`--by` belongs to tenancy: `chy add tenancy --by database`".into()),
    };
    if tenants.is_some() && !chy_features.contains(&"auth") {
        // Logins have to stay inside their tenant.
        chy_features.push("auth");
    }

    for tool in tools {
        step(&format!("installing {tool}"));
        run(Command::new("cargo").args(["install", tool, "--locked", "--version", crate::upgrade::CLI_VERSION]))?;
        ok(&format!("{tool} is installed"));
    }
    if !chy_features.is_empty() {
        let list = chy_features.join(",");
        step(&format!("enabling chyabrung features: {list}"));
        cargo_add(&["chyabrung", "--features", &list])?;
    }
    if chy_features.iter().any(|f| *f == "mail" || *f == "full") {
        step("adding src/mail/, templates/mail/layout.html and the MAIL_* settings");
        crate::make::setup_mail()?;
    }
    if chy_features.iter().any(|f| *f == "storage" || *f == "full") {
        step("adding src/config/filesystems.rs");
        crate::make::setup_storage()?;
    }
    if testing {
        step("adding chyabrung-testing as a dev-dependency");
        cargo_add(&["--dev", "chyabrung-testing", "--features", "db,auth"])?;
    }
    let app = std::path::Path::new(".");
    for name in &files {
        step(&format!("adding {name}"));
        match name.as_str() {
            "ui" => crate::ui::add_ui(app)?,
            "seo" => crate::ui::add_seo(app)?,
            "react" => crate::react::add(app)?,
            _ => crate::ui::add_pwa(app, &crate::util::package_name()?)?,
        }
    }
    if chy_features.is_empty() && !testing {
        return Ok(());
    }
    ok("Cargo.toml updated — the new crates download on your next build");
    tenants.map_or(Ok(()), crate::tenancy::set_up)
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
        let err = run_add(&["nope".into()], None).unwrap_err();
        assert!(err.contains("unknown feature"));
    }
}
