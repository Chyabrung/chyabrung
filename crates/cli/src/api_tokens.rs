//! `chy make:api-tokens`: named API tokens that users make and revoke.
//!
//! Apps with views get a settings page; apps with only controllers get JSON
//! endpoints.

use crate::resource::{rebuild_migrations, register_module};
use crate::two_factor::{declare, edit, insert_after};
use crate::util::{write_new, CliResult};
use std::path::Path;

const HANDLERS: &str = include_str!("../assets/api_tokens/api_tokens.rs");
const VIEW: &str = include_str!("../assets/api_tokens/index.html");
const CONTROLLER: &str = include_str!("../assets/api_tokens/controller.rs");

const API_ROUTES: &str = "    route.prefix(\"/api-tokens\").middleware(require_login()).group(|route| {
        route.get(\"/\", ApiTokenController::index);
        route.post(\"/\", ApiTokenController::store);
        route.delete(\"/{id}\", ApiTokenController::destroy);
    });";

/// Create the files and connect them.
pub fn run() -> CliResult {
    let manifest = std::fs::read_to_string("Cargo.toml").map_err(|_| "no Cargo.toml here: run `chy make:api-tokens` inside a Chyabrung app")?;
    if !manifest.contains("\"auth\"") && !manifest.contains("\"full\"") {
        return Err("API tokens need the auth feature: run `chy add auth postgres` first (or mysql / sqlite)".into());
    }
    let views = Path::new("views").is_dir() && !crate::auth::is_api();
    if !views && !Path::new("src/controllers").is_dir() {
        return Err("this app has no views/ and no src/controllers/, so there is nothing to connect. See docs/api-tokens.md for the few lines to add".into());
    }
    let files: &[(&str, &str)] = if views {
        &[("src/api_tokens.rs", HANDLERS), ("views/api_tokens/index.chy.rs", VIEW)]
    } else {
        &[("src/controllers/api_token_controller.rs", CONTROLLER)]
    };
    if let Some((path, _)) = files.iter().find(|(p, _)| Path::new(p).exists()) {
        return Err(format!("{path} already exists; nothing was created"));
    }
    for (path, content) in files {
        write_new(Path::new(path), content)?;
    }
    let ts = crate::util::timestamp();
    write_new(Path::new(&format!("migrations/{ts}_create_api_tokens_table.rs")), &crate::make::migration_rs("create_api_tokens_table"))?;
    rebuild_migrations();

    let mut todo = Vec::new();
    if views {
        if !edit("src/lib.rs", |src| declare(src, "api_tokens"))? {
            todo.push("add to src/lib.rs:\n      pub mod api_tokens;".to_string());
        }
        if !edit("src/lib.rs", add_page_routes)? {
            todo.push("add to your App:\n      .routes(crate::api_tokens::routes)".to_string());
        }
    } else {
        register_module(Path::new("src/controllers"), "api_token_controller", Some("ApiTokenController"))?;
        if !edit("src/routes/api.rs", add_api_routes)? {
            todo.push(format!("add to `pub fn routes` in src/routes/api.rs:\n{API_ROUTES}"));
        }
    }
    if !edit("src/lib.rs", accept_tokens)? {
        todo.push("accept the tokens in your App; `identity` turns your User into an Identity:\n      .middleware(authenticate().api_tokens(|user: &User| user.identity()))".to_string());
    }

    println!();
    for t in todo {
        println!("  {t}\n");
    }
    println!("  next: `chy db:migrate` to create the `api_tokens` table");
    if views {
        println!("  page: /settings/api-tokens");
    } else {
        println!("  API: GET and POST /api-tokens, DELETE /api-tokens/{{id}}");
    }
    println!("  use a token: curl -H \"Authorization: Bearer chy_...\"");
    Ok(())
}

fn add_page_routes(src: &str) -> Option<String> {
    insert_after(src, "\n        .routes(routes::routes)", "\n        .routes(crate::api_tokens::routes)")
}

fn add_api_routes(src: &str) -> Option<String> {
    let start = src.find("pub fn routes(")?;
    let end = start + src[start..].find("\n}")?;
    let import = if src.contains("use crate::controllers::*;") { "" } else { "use crate::controllers::ApiTokenController;\n" };
    Some(format!("{import}{}\n\n{API_ROUTES}{}", &src[..end], &src[end..]))
}

/// Next to JWTs, when the `User` model has the `identity` they are made of.
fn accept_tokens(src: &str) -> Option<String> {
    let user = std::fs::read_to_string("src/models/user.rs").ok()?;
    user.contains("fn identity(&self) -> Identity").then(|| connect_tokens(src))?
}

fn connect_tokens(src: &str) -> Option<String> {
    if src.contains("authenticate()") {
        return insert_after(src, "authenticate().jwt(jwt)", ".api_tokens(models::User::identity)");
    }
    insert_after(src, "\n        .middleware(database_sessions(key))", "\n        .middleware(authenticate().api_tokens(models::User::identity))")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_app_accepts_the_tokens() {
        let app = include_str!("../starter/src/lib.rs").replace("\r\n", "\n");
        let ready = connect_tokens(&app).unwrap();
        assert!(ready.contains(".middleware(authenticate().api_tokens(models::User::identity))\n        .middleware(csrf())"), "{ready}");
        let login = crate::auth::use_tokens(&app, "/api/auth/token").unwrap();
        assert!(connect_tokens(&login).unwrap().contains("authenticate().jwt(jwt).api_tokens(models::User::identity)"));
    }

    #[test]
    fn connects_routes() {
        let lib = "pub mod routes;\n\nfn app() {\n    App::new()\n        .routes(routes::routes)\n}\n";
        let lib = add_page_routes(&declare(lib, "api_tokens").unwrap()).unwrap();
        assert!(lib.contains("pub mod routes;\npub mod api_tokens;") && lib.contains("\n        .routes(crate::api_tokens::routes)"), "{lib}");
        let api = add_api_routes("use chyabrung::prelude::*;\n\npub fn routes(route: &mut Route) {\n    route.get(\"/me\", me);\n}\n").unwrap();
        assert!(api.starts_with("use crate::controllers::ApiTokenController;") && api.trim_end().ends_with("    });\n}"), "{api}");
        assert!(add_page_routes("fn app() {}").is_none());
    }
}
