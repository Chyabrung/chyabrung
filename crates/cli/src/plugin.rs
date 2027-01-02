//! `chy make:plugin`: a part of the app in a crate of its own.

use crate::two_factor::{edit, insert_after};
use crate::util::{pascal, run, snake, write_new, CliResult};
use std::path::Path;
use std::process::Command;

const BUILD: &str = "fn main() {
    println!(\"cargo:rerun-if-changed=migrations\");
    println!(\"cargo:rerun-if-changed=views\");
}
";

/// `chy make:plugin Reports`: the crate `plugins/reports/`, connected to the app.
pub fn make(name: &str) -> CliResult {
    let file = snake(name);
    crate::util::check_name(name, &file)?;
    let manifest = std::fs::read_to_string("Cargo.toml").map_err(|_| "no Cargo.toml here: run `chy make:plugin` inside a Chyabrung app")?;
    let app: toml::Table = manifest.parse().map_err(|e| format!("Cargo.toml: {e}"))?;
    if taken(&app, &file) || Path::new(&format!("src/{file}.rs")).exists() || Path::new("src").join(&file).exists() {
        return Err(format!("the name `{file}` is already used in this app; choose another name for the plugin"));
    }
    let dir = Path::new("plugins").join(&file);
    if dir.exists() {
        return Err(format!("plugins/{file} already exists; nothing was created"));
    }
    let on = crate::util::features(&manifest);
    let db = ["db", "sqlite", "postgres", "mysql", "redis", "jobs-db", "notifications", "passkeys"].iter().any(|f| on.iter().any(|o| o == f));
    let chyabrung = dependency(&app, db).ok_or("`chyabrung` is not in the [dependencies] of Cargo.toml: run `chy make:plugin` inside a Chyabrung app")?;
    let layout = Path::new("views/layouts/app.chy.rs").is_file();

    write_new(&dir.join("Cargo.toml"), &cargo_toml(&file, &chyabrung))?;
    write_new(&dir.join("build.rs"), BUILD)?;
    write_new(&dir.join("src/lib.rs"), &source(&file, db))?;
    write_new(&dir.join("views/index.chy.rs"), &page(&file, layout))?;
    write_new(&dir.join("migrations/.gitkeep"), "")?;
    run(Command::new("cargo").args(["add", "--quiet", "--path", &format!("plugins/{file}")]))?;

    let ty = pascal(&file);
    if !edit("src/lib.rs", |src| add_plugin(src, &file, &ty))? {
        println!("  add to your `App`:      .plugin({file}::{ty}::new())");
    }
    if db && !edit("src/lib.rs", |src| add_migrations(src, &file))? {
        println!("  add to your `migrator`: .with({file}::migrator())");
    }
    println!();
    println!("  look:    `chy dev`, then http://127.0.0.1:2007/{}", file.replace('_', "-"));
    if db {
        println!("  a table: run `chy make:migration create_..._table` in plugins/{file}, then `chy db:migrate` here");
    }
    Ok(())
}

/// Whether a crate called `name` would be mistaken for another one.
fn taken(app: &toml::Table, name: &str) -> bool {
    let same = |other: &str| other.replace('-', "_") == name;
    let package = app.get("package").and_then(|p| p.get("name")).and_then(|n| n.as_str());
    let mut used = ["dependencies", "dev-dependencies", "build-dependencies"].into_iter().filter_map(|s| app.get(s)?.as_table()).flat_map(|t| t.keys());
    ["std", "core", "alloc", "test", "proc_macro"].contains(&name) || package.is_some_and(same) || used.any(|d| same(d))
}

/// The `chyabrung` the app uses, as a dependency of the plugin.
fn dependency(app: &toml::Table, db: bool) -> Option<String> {
    let used = app.get("dependencies")?.get("chyabrung")?;
    let mut parts = Vec::new();
    if let Some(version) = used.as_str() {
        parts.push(format!("version = {}", toml::Value::from(version)));
    }
    for key in ["version", "path", "git", "branch", "tag", "rev", "workspace"] {
        let Some(value) = used.as_table().and_then(|t| t.get(key)) else { continue };
        let value = match value.as_str() {
            Some(path) if key == "path" && !Path::new(path).is_absolute() => toml::Value::from(format!("../../{}", path.replace('\\', "/"))),
            _ => value.clone(),
        };
        parts.push(format!("{key} = {value}"));
    }
    if db {
        parts.push("features = [\"db\"]".into());
    }
    Some(format!("{{ {} }}", parts.join(", ")))
}

fn cargo_toml(name: &str, chyabrung: &str) -> String {
    format!(
        r#"[package]
name = "{name}"
version = "0.1.0"
edition = "2021"
description = "A plugin for Chyabrung apps"

[dependencies]
chyabrung = {chyabrung}
serde = {{ version = "1", features = ["derive"] }}
"#
    )
}

fn source(name: &str, db: bool) -> String {
    let ty = pascal(name);
    let migrator = if db {
        format!(
            r#"
pub fn migrator() -> Migrator {{
    chyabrung::db::migrations!().for_plugin("{name}")
}}
"#
        )
    } else {
        String::new()
    };
    format!(
        r#"use chyabrung::plugin::{{self, PluginViews}};
use chyabrung::prelude::*;

#[derive(Default)]
pub struct {ty};

impl {ty} {{
    pub fn new() -> Self {{
        Self
    }}
}}

impl Plugin for {ty} {{
    fn name(&self) -> &'static str {{
        "{name}"
    }}

    fn views(&self) -> PluginViews {{
        plugin::views!()
    }}

    fn setup(self, app: App) -> App {{
        app.routes(routes)
    }}
}}
{migrator}
fn routes(route: &mut Route) {{
    route.get("/{url}", index).name("{name}.index");
}}

async fn index() -> View {{
    view("{name}::index", ())
}}
"#,
        url = name.replace('_', "-")
    )
}

fn page(name: &str, layout: bool) -> String {
    if layout {
        crate::make::view_source(name)
    } else {
        format!("<h1>{}</h1>\n", pascal(name))
    }
}

/// Add the plugin before the routes of the app.
fn add_plugin(src: &str, name: &str, ty: &str) -> Option<String> {
    let routes = "\n        .routes(";
    (src.matches(routes).count() == 1).then(|| src.replacen(routes, &format!("\n        .plugin({name}::{ty}::new()){routes}"), 1))
}

fn add_migrations(src: &str, name: &str) -> Option<String> {
    insert_after(src, "chyabrung::db::migrations!()", &format!(".with({name}::migrator())"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: &str = include_str!("../starter/src/lib.rs");

    #[test]
    fn connects_plugins_to_a_new_app() {
        let app = APP.replace("\r\n", "\n");
        let once = add_migrations(&add_plugin(&app, "reports", "Reports").unwrap(), "reports").unwrap();
        let twice = add_migrations(&add_plugin(&once, "blog", "Blog").unwrap(), "blog").unwrap();
        assert!(twice.contains(".plugin(reports::Reports::new())\n        .plugin(blog::Blog::new())\n        .routes("), "{twice}");
        assert!(twice.contains("migrations!().with(blog::migrator()).with(reports::migrator())"), "{twice}");
        assert!(add_plugin("fn main() {}", "a", "A").is_none() && add_migrations("fn main() {}", "a").is_none());
    }

    #[test]
    fn the_crate_of_a_plugin() {
        for db in [true, false] {
            let src = source("user_reports", db);
            syn::parse_file(&src).unwrap();
            assert!(src.contains("pub struct UserReports;") && src.contains("\"/user-reports\"") && !src.contains("//"), "{src}");
            assert_eq!(src.contains("Migrator"), db);
        }
        let app = |dep: &str| format!("[package]\nname = \"my-shop\"\n[dependencies]\nchyabrung = {dep}\nserde_json = \"1\"").parse::<toml::Table>().unwrap();
        assert_eq!(dependency(&app("\"0.4\""), true).unwrap(), "{ version = \"0.4\", features = [\"db\"] }");
        let local = dependency(&app("{ path = \"../framework\", features = [\"sqlite\"] }"), false).unwrap();
        assert_eq!(local, "{ path = \"../../../framework\" }");
        cargo_toml("reports", &local).parse::<toml::Table>().unwrap();
        for used in ["my_shop", "serde_json", "core", "chyabrung"] {
            assert!(taken(&app("\"0.4\""), used), "{used}");
        }
        assert!(!taken(&app("\"0.4\""), "reports"));
    }
}
