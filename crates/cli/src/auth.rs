//! `chy make:auth`: an API for register, login, password reset and email
//! verification, connected to the app. The pages are up to the app.

use crate::resource::{rebuild_migrations, register_module};
use crate::two_factor::{add_api_check, add_code_field, edit, insert_after};
use crate::util::{features, write_new, CliResult};
use std::path::Path;

const REQUESTS: &str = include_str!("../assets/auth/requests.rs");
const TESTS: &str = include_str!("../assets/auth/tests.rs");
/// The model and table of the users, which a new app already has.
const USER: &str = include_str!("../starter/src/models/user.rs");
const USERS_TABLE: &str = include_str!("../starter/migrations/20260101000000_create_users_table.rs");
const USER_FILE: &str = "src/models/user.rs";

/// The controller, whose login other commands add their check to.
pub(crate) const CONTROLLER_FILE: &str = "src/controllers/auth_controller.rs";
const CONTROLLER: &str = include_str!("../assets/auth/controller.rs");

const FILES: &[(&str, &str)] = &[
    ("src/requests/auth.rs", REQUESTS),
    (CONTROLLER_FILE, CONTROLLER),
    ("src/middleware/verified.rs", include_str!("../assets/auth/verified.rs")),
    ("src/mail/reset_password.rs", include_str!("../assets/auth/reset_password.rs")),
    ("src/mail/account_exists.rs", include_str!("../assets/auth/account_exists.rs")),
    ("templates/mail/account_exists.html", include_str!("../assets/auth/account_exists.html")),
    ("src/mail/verify_email.rs", include_str!("../assets/auth/verify_email.rs")),
    ("templates/mail/reset_password.html", include_str!("../assets/auth/reset_password.html")),
    ("templates/mail/verify_email.html", include_str!("../assets/auth/verify_email.html")),
];

const ROUTES: &str = r#"    route.prefix("/auth").group(|route| {
        route.post("/register", AuthController::register).middleware(Throttle::per_minute(10).bucket("register"));
        route.post("/login", AuthController::login).middleware(Throttle::per_minute(10).bucket("login"));
        route.post("/logout", AuthController::logout);
        route.post("/token", AuthController::token).middleware(Throttle::per_minute(10).bucket("login"));
        route.post("/token/refresh", AuthController::refresh_token).middleware(Throttle::per_minute(30).bucket("refresh"));
        route.post("/token/logout", AuthController::logout_token);
        route.post("/forgot-password", AuthController::forgot_password).middleware(Throttle::per_minute(5).bucket("forgot"));
        route.post("/reset-password", AuthController::reset_password).middleware(Throttle::per_minute(10).bucket("reset"));
        route.get("/verify-email/{id}/{token}", AuthController::verify_email);
        route.post("/resend-verification", AuthController::resend_verification).middleware(Throttle::per_minute(5).bucket("verify"));
        route.middleware(require_login()).group(|route| {
            route.get("/me", AuthController::me);
            route.get("/devices", AuthController::devices);
            route.delete("/devices/{id}", AuthController::logout_device);
            route.post("/change-password", AuthController::change_password).middleware(Throttle::per_minute(10).bucket("password"));
            route.post("/logout-others", AuthController::logout_others).middleware(Throttle::per_minute(10).bucket("password"));
        });
    });"#;

/// Whether the login of the app is the API that `chy make:auth` made.
pub(crate) fn is_api() -> bool {
    Path::new(CONTROLLER_FILE).exists()
}

/// Create the files and connect them.
pub fn run() -> CliResult {
    let manifest = std::fs::read_to_string("Cargo.toml").map_err(|_| "no Cargo.toml here: run `chy make:auth` inside a Chyabrung app")?;
    let on = features(&manifest);
    let has = |name: &str| on.iter().any(|f| f == name || f == "full");
    if !has("auth") {
        return Err("login needs the auth feature: run `chy add auth postgres` first (or mysql / sqlite)".into());
    }
    if let Some(path) = FILES.iter().map(|(path, _)| *path).chain(["tests/auth.rs"]).find(|path| Path::new(path).exists()) {
        return Err(format!("{path} already exists; nothing was created"));
    }
    let user = std::fs::read_to_string(USER_FILE).ok();
    let users_table = migration_of("create_users_table");
    if let Some(src) = &user {
        fits(USER_FILE, src, &["fn identity(&self) -> Identity", "password_hash", "email_verified_at"])?;
    }
    if let Some(file) = &users_table {
        let path = format!("migrations/{file}");
        fits(&path, &std::fs::read_to_string(&path).unwrap_or_default(), &["password_hash", "email_verified_at"])?;
    }
    if !has("mail") {
        crate::add::run_add(&["mail".into()], None)?;
    }
    crate::make::setup_mail()?;

    for (path, content) in FILES {
        write_new(Path::new(path), content)?;
    }
    if user.is_none() {
        write_new(Path::new(USER_FILE), USER)?;
    }
    if Path::new("src/controllers/two_factor_controller.rs").exists() {
        edit("src/requests/auth.rs", add_code_field)?;
        edit(CONTROLLER_FILE, add_api_check)?;
    }
    register_module(Path::new("src/requests"), "auth", None)?;
    register_module(Path::new("src/controllers"), "auth_controller", Some("AuthController"))?;
    register_module(Path::new("src/models"), "user", Some("User"))?;
    register_module(Path::new("src/middleware"), "verified", Some("verified"))?;
    register_module(Path::new("src/mail"), "reset_password", Some("ResetPassword"))?;
    register_module(Path::new("src/mail"), "account_exists", Some("AccountExists"))?;
    register_module(Path::new("src/mail"), "verify_email", Some("VerifyEmail"))?;
    for folder in ["requests", "controllers", "models", "middleware"] {
        crate::make::declare_mod(folder)?;
    }

    let ts = crate::util::migration_timestamp();
    if users_table.is_none() {
        write_new(Path::new(&format!("migrations/{ts}_create_users_table.rs")), USERS_TABLE)?;
    }
    if migration_of("create_sessions_table").is_none() {
        write_new(Path::new(&format!("migrations/{ts}_create_sessions_table.rs")), &crate::make::migration_rs("create_sessions_table"))?;
    }
    rebuild_migrations();

    let mut todo = Vec::new();
    if crate::tenancy::of_app() == Some(crate::tenancy::By::Column) {
        todo.extend(crate::tenancy::users()?);
    }
    let connected = edit("src/routes/api.rs", add_routes)?;
    if !connected {
        todo.push(format!("add to `pub fn routes` in src/routes/api.rs:\n{ROUTES}"));
    }
    let stored = edit("src/lib.rs", use_database_sessions)?;
    if !stored {
        todo.push(
            "keep the sessions in the database, so that they can be ended. In your App, instead of `.middleware(sessions(key))`:\n      .state(key.clone())\n      .middleware(database_sessions(key))"
                .to_string(),
        );
    }
    let tokens = edit("src/lib.rs", |src| use_tokens(src, "/api/auth/token"))?;
    if !tokens {
        todo.push(tokens_todo("/api/auth/token"));
    }
    if connected && stored && tokens {
        write_new(Path::new("tests/auth.rs"), &crate::tenancy::test(TESTS.replace("\r\n", "\n").replace("{{crate_name}}", &crate_name(&manifest))))?;
    }

    println!();
    for t in todo {
        println!("  {t}\n");
    }
    println!("  next:  `chy db:migrate`, then `chy test`");
    println!("  API:   POST /api/auth/register, /login, /logout, /forgot-password, /reset-password; GET /api/auth/me");
    println!("  apps:  POST /api/auth/token answers with tokens instead of a cookie, /token/refresh with the next ones; GET /api/auth/devices lists the logins");
    println!("  page:  the email for a new password links to /reset-password?id=..&token=.. on your site. Make that page, and send both to POST /api/auth/reset-password");
    println!("  rule:  users confirm their email before the first login; nobody can find out who has an account");
    println!("  mail:  emails show in the terminal until you set MAIL_MAILER; on a server also set APP_URL");
    Ok(())
}

/// Whether a file the app already has can be used for the login.
fn fits(path: &str, src: &str, needs: &[&str]) -> CliResult {
    let missing: Vec<String> = needs.iter().filter(|need| !src.contains(*need)).map(|need| format!("`{need}`")).collect();
    if missing.is_empty() {
        return Ok(());
    }
    Err(format!("{path} has no {}, which the login needs. Add it first; nothing was created", missing.join(" and no ")))
}

fn migration_of(name: &str) -> Option<String> {
    let files = std::fs::read_dir("migrations").ok()?;
    files.flatten().map(|f| f.file_name().to_string_lossy().into_owned()).find(|f| f.contains(name))
}

fn crate_name(manifest: &str) -> String {
    let table: toml::Table = manifest.parse().unwrap_or_default();
    let name = |part: &str| table.get(part)?.get("name")?.as_str();
    name("lib").or_else(|| name("package")).unwrap_or("app").replace('-', "_")
}

fn add_routes(src: &str) -> Option<String> {
    let start = src.find("pub fn routes(")?;
    let end = start + src[start..].find("\n}")?;
    let import = if src.contains("use crate::controllers::*;") { "" } else { "use crate::controllers::AuthController;\n" };
    Some(format!("{import}{}\n\n{ROUTES}{}", &src[..end], &src[end..]))
}

fn use_database_sessions(src: &str) -> Option<String> {
    if src.contains("database_sessions(") {
        return Some(src.to_string());
    }
    let old = "\n        .middleware(sessions(key))";
    let src = insert_after(src, old, "@")?;
    Some(src.replacen(&format!("{old}@"), "\n        .state(key.clone())\n        .middleware(database_sessions(key))", 1))
}

/// Accept access tokens, and let apps without cookies reach the routes under
/// `path` that give them.
pub(crate) fn use_tokens(src: &str, path: &str) -> Option<String> {
    let mut src = src.to_string();
    if !(src.contains(".jwt(jwt)") && src.contains(".state(jwt")) {
        if src.contains("jwt") || src.matches("\n    App::new()\n").count() != 1 {
            return None;
        }
        let ready = "\n    let jwt = Jwt::with_key(key.derive(\"jwt\")).ttl(15.minutes());\n    App::new()\n        .state(jwt.clone())\n";
        src = src.replacen("\n    App::new()\n", ready, 1);
        src = match src.matches("authenticate()").count() {
            0 => insert_after(&src, "\n        .middleware(database_sessions(key))", "\n        .middleware(authenticate().jwt(jwt))")?,
            _ => insert_after(&src, "authenticate()", ".jwt(jwt)")?,
        };
    }
    let exempt = format!(".exempt(\"{path}\")");
    if src.contains("csrf()") && !src.contains(&exempt) {
        src = insert_after(&src, "csrf()", &exempt)?;
    }
    Some(src)
}

pub(crate) fn tokens_todo(path: &str) -> String {
    format!("accept access tokens in your App:\n      let jwt = Jwt::with_key(key.derive(\"jwt\")).ttl(15.minutes());\n      .state(jwt.clone())\n      .middleware(authenticate().jwt(jwt))\n      .middleware(csrf().exempt(\"{path}\"))")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unix(file: &str) -> String {
        file.replace("\r\n", "\n")
    }

    #[test]
    fn connects_a_new_app() {
        let ready = unix(include_str!("../starter/src/lib.rs"));
        assert!(ready.contains(".state(key.clone())\n        .middleware(database_sessions(key))\n        .middleware(csrf())"), "{ready}");
        assert_eq!(use_database_sessions(&ready).unwrap(), ready);
        let older = ready.replace(".state(key.clone())\n        .middleware(database_sessions(key))", ".middleware(sessions(key))");
        assert_eq!(use_database_sessions(&older).unwrap(), ready);
        let api = add_routes(&unix(include_str!("../starter/src/routes/api.rs"))).unwrap();
        assert!(api.starts_with("use crate::controllers::AuthController;") && api.contains("route.get(\"/hello\", hello);"), "{api}");
        syn::parse_file(&api).unwrap();
        assert!(add_routes("fn app() {}").is_none() && use_database_sessions("").is_none());
    }

    #[test]
    fn accepts_tokens() {
        let app = unix(include_str!("../starter/src/lib.rs"));
        let ready = use_tokens(&app, "/api/auth/token").unwrap();
        syn::parse_file(&ready).unwrap();
        assert!(ready.contains(".middleware(database_sessions(key))\n        .middleware(authenticate().jwt(jwt))\n        .middleware(csrf().exempt(\"/api/auth/token\"))"), "{ready}");
        assert!(ready.contains("    App::new()\n        .state(jwt.clone())\n"), "{ready}");
        assert_eq!(use_tokens(&ready, "/api/auth/token").unwrap(), ready);
        assert!(use_tokens(&ready, "/api/passkey").unwrap().contains(".jwt(jwt)") && use_tokens("fn app() {}", "/x").is_none());
        let api_tokens = app.replace(".middleware(csrf())", ".middleware(authenticate().api_tokens(models::User::identity))\n        .middleware(csrf())");
        assert!(use_tokens(&api_tokens, "/x").unwrap().contains("authenticate().jwt(jwt).api_tokens("));
    }

    #[test]
    fn what_it_writes_is_rust_without_comments() {
        let tests = TESTS.replace("{{crate_name}}", "app");
        let rust = FILES.iter().filter(|(path, _)| path.ends_with(".rs")).map(|(path, src)| (*path, *src));
        for (path, src) in rust.chain([("tests", tests.as_str()), ("users", USERS_TABLE), (USER_FILE, USER)]) {
            syn::parse_file(src).unwrap_or_else(|e| panic!("{path}: {e}"));
            assert!(!src.contains("//"), "{path}");
        }
    }

    #[test]
    fn two_factor_finds_the_login() {
        assert!(add_code_field(&unix(REQUESTS)).unwrap().contains("pub remember: bool,\n    pub code: Option<String>,\n}"));
        assert!(add_api_check(&unix(CONTROLLER)).unwrap().contains("let user = user.ok_or_else(invalid)?;\n    TwoFactor::check(user.id, input.code.as_deref()).await?;"));
    }

    #[test]
    fn the_users_of_a_new_app_fit() {
        assert!(fits(USER_FILE, USER, &["fn identity(&self) -> Identity", "password_hash", "email_verified_at"]).is_ok());
        assert!(fits("migrations/users", USERS_TABLE, &["password_hash", "email_verified_at"]).is_ok());
        let other = fits(USER_FILE, "pub struct User { password: String }", &["password_hash", "email_verified_at"]).unwrap_err();
        assert!(other.contains("`password_hash` and no `email_verified_at`"), "{other}");
    }

    #[test]
    fn the_name_of_the_crate() {
        assert_eq!(crate_name("[package]\nname = \"my-app\"\n"), "my_app");
        assert_eq!(crate_name("[package]\nname = \"my-app\"\n[lib]\nname = \"shop\"\n"), "shop");
    }
}
