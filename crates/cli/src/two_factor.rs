//! `chy make:two-factor`: two-factor authentication with authenticator apps.
//!
//! Apps with views get the two pages and their form
//! handlers; apps with only controllers get JSON endpoints.

use crate::resource::{rebuild_migrations, register_module};
use crate::util::{ok, write_new, CliResult};
use std::path::Path;

const HANDLERS: &str = include_str!("../assets/two_factor/two_factor.rs");
const LOGIN_VIEW: &str = include_str!("../assets/two_factor/login.html");
const SETTINGS_VIEW: &str = include_str!("../assets/two_factor/settings.html");
const CONTROLLER: &str = include_str!("../assets/two_factor/controller.rs");

const SESSION_LOGIN: &str = "      if TwoFactor::challenge(&session, &identity).await? {
          return Ok(Redirect::to(\"/two-factor\"));
      }
      session.login(&identity)?;";

const API_CHECK: &str = "TwoFactor::check(user.id, input.code.as_deref()).await?;";

/// Create the files and connect them.
pub fn run() -> CliResult {
    let manifest = std::fs::read_to_string("Cargo.toml").map_err(|_| "no Cargo.toml here: run `chy make:two-factor` inside a Chyabrung app")?;
    if !manifest.contains("\"auth\"") && !manifest.contains("\"full\"") {
        return Err("two-factor needs the auth feature: run `chy add auth postgres` first (or mysql / sqlite)".into());
    }
    let views = Path::new("views").is_dir() && !crate::auth::is_api();
    let api = Path::new("src/controllers").is_dir();
    if !views && !api {
        return Err("this app has no views/ and no src/controllers/, so there is nothing to connect. See docs/two-factor.md for the few lines to add".into());
    }
    let files: &[(&str, &str)] = if views {
        &[
            ("src/two_factor.rs", HANDLERS),
            ("views/two_factor/login.chy.rs", LOGIN_VIEW),
            ("views/two_factor/settings.chy.rs", SETTINGS_VIEW),
        ]
    } else {
        &[("src/controllers/two_factor_controller.rs", CONTROLLER)]
    };
    if let Some((path, _)) = files.iter().find(|(p, _)| Path::new(p).exists()) {
        return Err(format!("{path} already exists; nothing was created"));
    }
    for (path, content) in files {
        write_new(Path::new(path), content)?;
    }
    let ts = crate::util::timestamp();
    write_new(Path::new(&format!("migrations/{ts}_create_two_factor_table.rs")), &crate::make::migration_rs("create_two_factor_table"))?;
    rebuild_migrations();

    let mut todo = Vec::new();
    if views {
        if !edit("src/lib.rs", |src| declare(src, "two_factor"))? {
            todo.push("add to src/lib.rs:\n      pub mod two_factor;".to_string());
        }
        let connected = edit("src/lib.rs", add_page_routes)?;
        if !connected {
            todo.push("add to your App:\n      .routes(crate::two_factor::routes)".to_string());
        }
        todo.push(format!("in your login handler, after the password check:\n{SESSION_LOGIN}"));
    } else {
        register_module(Path::new("src/controllers"), "two_factor_controller", Some("TwoFactorController"))?;
        if !edit("src/routes/api.rs", add_api_routes)? {
            todo.push(format!("add to `pub fn routes` in src/routes/api.rs:\n{API_ROUTES}"));
        }
        let field = edit("src/requests/auth.rs", add_code_field)?;
        if !(field && edit("src/controllers/auth_controller.rs", add_api_check)?) {
            todo.push(format!(
                "add `pub code: Option<String>` to the login request, and in the login handler, after the password check:\n      {API_CHECK}"
            ));
        }
    }

    println!();
    for t in todo {
        println!("  {t}\n");
    }
    println!("  next: `chy db:migrate` to create the `two_factor` table");
    if views {
        println!("  pages: /settings/two-factor turns it on and off, /two-factor asks for the code at login");
    } else {
        println!("  API: POST /api/two-factor (QR code), /api/two-factor/confirm and /api/two-factor/disable; login takes an optional `code`");
    }
    Ok(())
}

const API_ROUTES: &str = "    route.prefix(\"/two-factor\").group(|route| {
        route.post(\"/\", TwoFactorController::setup);
        route.post(\"/confirm\", TwoFactorController::confirm);
        route.post(\"/disable\", TwoFactorController::disable);
    });";

/// Change a file with `f`. `false` when the file is missing or `f` did not
/// find the place to change.
pub(crate) fn edit(path: &str, f: impl Fn(&str) -> Option<String>) -> CliResult<bool> {
    let Ok(old) = std::fs::read_to_string(path) else { return Ok(false) };
    let Some(new) = f(&old.replace("\r\n", "\n")) else { return Ok(false) };
    std::fs::write(path, new).map_err(|e| format!("cannot write {path}: {e}"))?;
    ok(&format!("updated {path}"));
    Ok(true)
}

/// Insert `new` after the only place `anchor` appears.
pub(crate) fn insert_after(src: &str, anchor: &str, new: &str) -> Option<String> {
    (src.matches(anchor).count() == 1).then(|| src.replacen(anchor, &format!("{anchor}{new}"), 1))
}

/// Add `pub mod name;` after the other modules.
pub(crate) fn declare(src: &str, name: &str) -> Option<String> {
    let mut lines: Vec<&str> = src.lines().collect();
    let at = lines.iter().rposition(|l| (l.starts_with("pub mod ") || l.starts_with("mod ")) && l.ends_with(';'))? + 1;
    let line = format!("pub mod {name};");
    lines.insert(at, &line);
    Some(lines.join("\n") + "\n")
}

fn add_page_routes(src: &str) -> Option<String> {
    insert_after(src, "\n        .routes(routes::routes)", "\n        .routes(crate::two_factor::routes)")
}

fn add_api_routes(src: &str) -> Option<String> {
    let start = src.find("pub fn routes(")?;
    let end = start + src[start..].find("\n}")?;
    let import = if src.contains("use crate::controllers::*;") { "" } else { "use crate::controllers::TwoFactorController;\n" };
    Some(format!("{import}{}\n\n{API_ROUTES}{}", &src[..end], &src[end..]))
}

pub(crate) fn add_code_field(src: &str) -> Option<String> {
    let start = src.find("pub struct LoginRequest {")?;
    let end = start + src[start..].find("\n}")?;
    Some(format!("{}\n    pub code: Option<String>,{}", &src[..end], &src[end..]))
}

pub(crate) fn add_api_check(src: &str) -> Option<String> {
    insert_after(src, "\n        let user = user.ok_or_else(invalid)?;", &format!("\n        {API_CHECK}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connects_an_api() {
        let routes = add_api_routes("use chyabrung::prelude::*;\n\npub fn routes(route: &mut Route) {\n    route.get(\"/me\", me);\n}\n").unwrap();
        assert!(routes.contains("TwoFactorController::confirm") && routes.trim_end().ends_with("});\n}"), "{routes}");
        let request = add_code_field("pub struct LoginRequest {\n    pub password: String,\n}\n").unwrap();
        assert!(request.contains("pub password: String,\n    pub code: Option<String>,\n}"), "{request}");
        assert!(add_api_check("fn login() {\n        let user = user.ok_or_else(invalid)?;\n}\n").unwrap().contains(API_CHECK));
    }

    #[test]
    fn connects_a_new_app() {
        let lib = add_page_routes(&declare(&include_str!("../starter/src/lib.rs").replace("\r\n", "\n"), "two_factor").unwrap()).unwrap();
        assert!(lib.contains("pub mod two_factor;") && lib.contains(".routes(routes::routes)\n        .routes(crate::two_factor::routes)"), "{lib}");
    }

    #[test]
    fn unknown_code_is_left_alone() {
        assert!(add_page_routes("fn app() {}").is_none());
        assert!(add_api_check("fn login() {}").is_none());
    }
}
