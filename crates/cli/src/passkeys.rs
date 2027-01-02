//! `chy make:passkeys`: login with a fingerprint, a face or a PIN.
//!
//! Apps with views get a login page and a settings page; apps with only
//! controllers get JSON endpoints.

use crate::resource::{rebuild_migrations, register_module};
use crate::two_factor::{declare, edit, insert_after};
use crate::util::{features, write_new, CliResult};
use std::path::Path;

const HANDLERS: &str = include_str!("../assets/passkeys/passkeys.rs");
const LOGIN_VIEW: &str = include_str!("../assets/passkeys/login.html");
const SETTINGS_VIEW: &str = include_str!("../assets/passkeys/settings.html");
const CONTROLLER: &str = include_str!("../assets/passkeys/controller.rs");

const API_ROUTES: &str = "    route.post(\"/passkey/options\", PasskeyController::options).middleware(Throttle::per_minute(20));
    route.post(\"/passkey/login\", PasskeyController::login).middleware(Throttle::per_minute(20));
    route.prefix(\"/passkeys\").middleware(require_login()).group(|route| {
        route.get(\"/\", PasskeyController::index);
        route.post(\"/\", PasskeyController::store);
        route.post(\"/options\", PasskeyController::setup);
        route.delete(\"/{id}\", PasskeyController::destroy);
    });";

/// Create the files and connect them.
pub fn run() -> CliResult {
    let manifest = std::fs::read_to_string("Cargo.toml").map_err(|_| "no Cargo.toml here: run `chy make:passkeys` inside a Chyabrung app")?;
    let on = features(&manifest);
    if !crate::util::has_feature(&manifest, "auth") {
        return Err("passkeys need the auth feature: run `chy add auth postgres` first (or mysql / sqlite)".into());
    }
    let views = Path::new("views").is_dir() && !crate::auth::is_api();
    if !views && !Path::new("src/controllers").is_dir() {
        return Err("this app has no views/ and no src/controllers/, so there is nothing to connect. See docs/passkeys.md for the few lines to add".into());
    }
    // With a `User` model that knows its identity, logging in uses its name and roles.
    let user = std::fs::read_to_string("src/models/user.rs").is_ok_and(|src| src.contains("fn identity(&self) -> Identity"));
    let (handlers, controller) = if user { (load_user(HANDLERS), load_user(CONTROLLER)) } else { (HANDLERS.into(), CONTROLLER.into()) };
    let files: &[(&str, &str)] = if views {
        &[("src/passkeys.rs", &handlers), ("views/passkeys/login.chy.rs", LOGIN_VIEW), ("views/passkeys/settings.chy.rs", SETTINGS_VIEW)]
    } else {
        &[("src/controllers/passkey_controller.rs", &controller)]
    };
    if let Some((path, _)) = files.iter().find(|(p, _)| Path::new(p).exists()) {
        return Err(format!("{path} already exists; nothing was created"));
    }
    if !on.iter().any(|f| f == "passkeys" || f == "full") {
        crate::add::run_add(&["passkeys".into()], None)?;
    }
    for (path, content) in files {
        write_new(Path::new(path), content)?;
    }
    let ts = crate::util::migration_timestamp();
    write_new(Path::new(&format!("migrations/{ts}_create_passkeys_table.rs")), &crate::make::migration_rs("create_passkeys_table"))?;
    rebuild_migrations();

    let mut todo = Vec::new();
    if views {
        if !edit("src/lib.rs", |src| declare(src, "passkeys"))? {
            todo.push("add to src/lib.rs:\n      pub mod passkeys;".to_string());
        }
        if !edit("src/lib.rs", add_page_routes)? {
            todo.push("add to your App:\n      .routes(crate::passkeys::routes)".to_string());
        }
    } else {
        register_module(Path::new("src/controllers"), "passkey_controller", Some("PasskeyController"))?;
        if !edit("src/routes/api.rs", add_api_routes)? {
            todo.push(format!("add to `pub fn routes` in src/routes/api.rs:\n{API_ROUTES}"));
        }
        if !edit("src/lib.rs", |src| crate::auth::use_tokens(src, "/api/passkey"))? {
            todo.push(crate::auth::tokens_todo("/api/passkey"));
        }
    }
    if !user {
        let file = files[0].0;
        todo.push(format!("`login` in {file} only knows the id of the user. If yours have names or roles, load the user there and put them in the `Identity`"));
    }

    println!();
    for t in todo {
        println!("  {t}\n");
    }
    println!("  next: `chy db:migrate` to create the tables");
    if views {
        println!("  pages: /settings/passkeys adds and removes passkeys, /passkey logs in with one");
    } else {
        println!("  API: POST /api/passkey/options and /api/passkey/login; GET and POST /api/passkeys, POST /api/passkeys/options, DELETE /api/passkeys/{{id}}");
    }
    println!("  on your computer open http://localhost, not http://127.0.0.1; on a server set APP_URL and use https");
    Ok(())
}

fn load_user(src: &str) -> String {
    src.replace("\r\n", "\n")
        .replacen("use chyabrung::prelude::*;\n", "use crate::models::User;\nuse chyabrung::prelude::*;\n", 1)
        .replace("let user_id = Passkey::verify(", "let user: User = Passkey::user(")
        .replace("Identity::new(user_id)", "user.identity()")
}

fn add_page_routes(src: &str) -> Option<String> {
    insert_after(src, "\n        .routes(routes::routes)", "\n        .routes(crate::passkeys::routes)")
}

fn add_api_routes(src: &str) -> Option<String> {
    let start = src.find("pub fn routes(")?;
    let end = start + src[start..].find("\n}")?;
    let import = if src.contains("use crate::controllers::*;") { "" } else { "use crate::controllers::PasskeyController;\n" };
    Some(format!("{import}{}\n\n{API_ROUTES}{}", &src[..end], &src[end..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connects_a_new_app() {
        let lib = add_page_routes(&declare(&include_str!("../starter/src/lib.rs").replace("\r\n", "\n"), "passkeys").unwrap()).unwrap();
        assert!(lib.contains("pub mod passkeys;") && lib.contains(".routes(routes::routes)\n        .routes(crate::passkeys::routes)"), "{lib}");
        assert!(add_page_routes("fn app() {}").is_none());
    }

    #[test]
    fn connects_an_api() {
        let api = add_api_routes("use chyabrung::prelude::*;\n\npub fn routes(route: &mut Route) {\n    route.get(\"/me\", me);\n}\n").unwrap();
        assert!(api.starts_with("use crate::controllers::PasskeyController;") && api.trim_end().ends_with("    });\n}"), "{api}");
    }

    #[test]
    fn logs_in_as_the_user_model() {
        for src in [HANDLERS, CONTROLLER] {
            let src = load_user(src);
            assert!(src.contains("let user: User = Passkey::user(&input.credential).await?;") && src.contains("&user.identity()"), "{src}");
            assert!(!src.contains("user_id") && src.starts_with("use crate::models::User;"), "{src}");
        }
    }
}
