//! Multi-tenancy from the command line: the question that `chy add tenancy`
//! asks, the changes to the app, and `chy tenant:create`.

use crate::resource::rebuild_migrations;
use crate::two_factor::{edit, insert_after};
use crate::util::{choose, features, ok, set_env_var, step, write_new, CliResult};
use chyabrung_db::Db;
use std::io::IsTerminal;
use std::path::Path;

/// Where the data of the tenants lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum By {
    /// One database for all, with a `tenant_id` column
    Column,
    /// A separate database for each tenant
    Database,
}

impl By {
    fn name(self) -> &'static str {
        match self {
            By::Column => "one database with a `tenant_id` column",
            By::Database => "a separate database for each tenant",
        }
    }
}

const USER_FILE: &str = "src/models/user.rs";
const SESSIONS: &str = "\n        .middleware(database_sessions(key))";

/// How the app in the current folder keeps its tenants, if it has any.
pub fn of_app() -> Option<By> {
    let src: String = ["src/lib.rs", "src/main.rs"].iter().filter_map(|file| std::fs::read_to_string(file).ok()).collect();
    way_of(&src)
}

fn way_of(src: &str) -> Option<By> {
    if src.contains("TenantDatabases") {
        return Some(By::Database);
    }
    src.contains("tenancy(").then_some(By::Column)
}

/// Whether every request is for a tenant, so that the framework always
/// decides the `tenant_id` and never the visitor.
pub fn sets_the_column() -> bool {
    of_app() == Some(By::Column) && std::fs::read_to_string("src/lib.rs").is_ok_and(|src| !src.contains(".optional()"))
}

/// The way to set the app up, asked before anything is changed. `None` when
/// the app has tenants already.
pub fn ask(by: Option<By>, adding: &[&str]) -> CliResult<Option<By>> {
    if let Some(now) = of_app() {
        return match by {
            Some(by) if by != now => Err(format!("this app keeps its tenants in {} already. Changing that means moving their data; nothing was changed", now.name())),
            _ => {
                ok(&format!("tenancy is set up already: {}", now.name()));
                Ok(None)
            }
        };
    }
    let manifest = std::fs::read_to_string("Cargo.toml").map_err(|e| format!("Cargo.toml: {e}"))?;
    let on = features(&manifest);
    let has = |name: &str| on.iter().any(|f| f == name) || adding.contains(&name);
    if !["postgres", "mysql", "sqlite", "full"].into_iter().any(has) {
        return Err("tenants are kept in a database: run `chy add tenancy postgres` (or mysql / sqlite)".into());
    }
    if by.is_some() {
        return Ok(by);
    }
    if !std::io::stdin().is_terminal() {
        println!("  tenants share one database, with a `tenant_id` column. For a database each, use `chy add tenancy --by database`");
        return Ok(Some(By::Column));
    }
    let answer = choose(
        "Where should the data of your tenants live?",
        &[
            "One database for all, with a `tenant_id` column (right for most apps)",
            "A separate database for each tenant (strictly apart, more to look after)",
        ],
    )?;
    Ok(Some(if answer == 0 { By::Column } else { By::Database }))
}

/// Connect tenancy to the app.
pub fn set_up(by: By) -> CliResult {
    step(&format!("setting up tenants: {}", by.name()));
    let mut todo = Vec::new();
    if migration_with("schema.create(\"tenants\"").is_none() {
        let ts = crate::util::migration_timestamp();
        write_new(Path::new(&format!("migrations/{ts}_create_tenants_table.rs")), &tenants_table(by))?;
    }
    if by == By::Column {
        todo.extend(users()?);
        for file in rust_files("tests") {
            edit(&file, |src| visit_a_tenant(src).filter(|new| new != src))?;
        }
    }
    rebuild_migrations();

    if !edit("src/lib.rs", |src| connect(src, by))? {
        todo.push(format!("in the `App` of src/lib.rs:\n{}", by_hand(by)));
    }
    if by == By::Database {
        let krate = crate::util::package_name()?.replace('-', "_");
        if !edit("src/main.rs", |src| migrate_tenants(src, &krate))? {
            todo.push(format!("in src/main.rs, after `m.run(&db)`:\n      {krate}::tenants(&db).migrate(&m).await"));
        }
    }
    for file in [".env", ".env.example"] {
        if std::fs::read_to_string(file).is_ok_and(|env| !env.contains("APP_DOMAIN=")) {
            set_env_var(Path::new(file), "APP_DOMAIN", "localhost")?;
        }
    }

    println!();
    for t in todo {
        println!("  {t}\n");
    }
    println!("  next:   `chy db:migrate`, then `chy tenant:create acme`, and open http://acme.localhost:{}", port());
    match by {
        By::Column => {
            println!("  tables: `chy make:resource` and `chy make:model` now add the `tenant_id`. Tables you made before need it too: table.big_integer(\"tenant_id\"), and `pub tenant_id: i64` in the model");
            println!("  note:   the app answers on the addresses of tenants only; users from before belong to no tenant until you set their `tenant_id`");
        }
        By::Database => println!("  note:   the address without a tenant is your main site, with the database of the app"),
    }
    println!("  server: set APP_DOMAIN to your domain, and point *.your-domain at the server");
    Ok(())
}

/// The users of an app with a `tenant_id` column: for `chy add tenancy`, and
/// for `chy make:auth` after it. Returns what is left to do by hand.
pub fn users() -> CliResult<Option<String>> {
    if !Path::new(USER_FILE).exists() {
        return Ok(None);
    }
    let done = |src: &str| src.contains("pub tenant_id:") && src.contains(".in_this_tenant()");
    let ready = std::fs::read_to_string(USER_FILE).is_ok_and(|src| done(&src)) || edit(USER_FILE, user_of_a_tenant)?;
    if migration_with("schema.create(\"users\"").is_some() && migration_with("add_tenant_id_to_users").is_none() {
        let ts = crate::util::migration_timestamp();
        write_new(Path::new(&format!("migrations/{ts}_add_tenant_id_to_users_table.rs")), USERS_MIGRATION)?;
        rebuild_migrations();
    }
    let left = "in src/models/user.rs, add `pub tenant_id: i64` to the struct, and `.in_this_tenant()` to the identity:\n      Identity::new(self.id.to_string()).with_name(&self.name).in_this_tenant()";
    Ok((!ready).then(|| left.to_string()))
}

/// A new migration, as the first one of the users may have run already.
const USERS_MIGRATION: &str = r#"use chyabrung::db::Schema;

pub fn up(schema: &mut Schema) {
    schema.alter("users", |table| {
        table.big_integer("tenant_id").default(0);
        table.drop_unique(&["email"]);
        table.unique_on(&["tenant_id", "email"]);
    });
}

pub fn down(schema: &mut Schema) {
    schema.alter("users", |table| {
        table.drop_unique(&["tenant_id", "email"]);
        table.drop_column("tenant_id");
        table.unique_on(&["email"]);
    });
}
"#;

fn tenants_table(by: By) -> String {
    let url = if by == By::Database { "        table.string(\"database_url\").nullable();\n" } else { "" };
    format!(
        r#"use chyabrung::db::Schema;

pub fn up(schema: &mut Schema) {{
    schema.create("tenants", |table| {{
        table.id();
        table.string("slug").unique();
        table.string("name");
{url}        table.timestamps();
    }});
}}

pub fn down(schema: &mut Schema) {{
    schema.drop_if_exists("tenants");
}}
"#
    )
}

fn user_of_a_tenant(src: &str) -> Option<String> {
    let src = if src.contains("pub tenant_id:") { src.to_string() } else { insert_after(src, "\n    pub id: i64,", "\n    pub tenant_id: i64,")? };
    if src.contains(".in_this_tenant()") {
        return Some(src);
    }
    let start = src.find("Identity::new(")?;
    // After the whole chain, before whatever ends the expression.
    let end = start + end_of_chain(&src[start..])?;
    Some(format!("{}.in_this_tenant(){}", &src[..end], &src[end..]))
}

/// Where `a(b).c(d)` ends.
fn end_of_chain(src: &str) -> Option<usize> {
    let mut end = end_of_call(src)?;
    while src[end..].trim_start().starts_with('.') {
        end += end_of_call(&src[end..])?;
    }
    Some(end)
}

/// Where the first `(..)` of `src` ends.
fn end_of_call(src: &str) -> Option<usize> {
    let mut depth = 0;
    for (i, c) in src.char_indices() {
        match c {
            '(' => depth += 1,
            ')' if depth == 1 => return Some(i + 1),
            ')' => depth -= 1,
            _ => {}
        }
    }
    None
}

fn connect(src: &str, by: By) -> Option<String> {
    let mut src = insert_after(src, "use chyabrung::prelude::*;\n", "use chyabrung::tenancy::*;\n")?;
    let (mut state, mut optional) = ("", "");
    if by == By::Database {
        (state, optional) = ("\n        .state(TenantDatabases::from_env())", ".optional()");
        let tenants = "\npub fn tenants(db: &Db) -> Tenants {\n    Tenants::new(DbResolver::new(db.clone())).databases(TenantDatabases::from_env())\n}\n";
        let at = src.find("\npub fn app(")?;
        src.insert_str(at, tenants);
    }
    let domain = "\n    let domain = std::env::var(\"APP_DOMAIN\").unwrap_or_else(|_| \"localhost\".into());\n    App::new()\n";
    if src.matches("\n    App::new()\n").count() != 1 {
        return None;
    }
    src = src.replacen("\n    App::new()\n", domain, 1);
    let shared = "\n        .state(db.clone())";
    if src.contains("\n        .state(db)") {
        src = src.replacen("\n        .state(db)", shared, 1);
    }
    src = insert_after(&src, shared, state)?;
    let at = src.find(SESSIONS).filter(|_| src.matches(SESSIONS).count() == 1)?;
    src.insert_str(at, &format!("\n        .middleware(tenancy(&domain, DbResolver::new(db.clone())){optional})"));
    // The guard looks at who is logged in, so it comes after both ways to know that.
    let mut end = src.find(SESSIONS)? + SESSIONS.len();
    if src[end..].starts_with("\n        .middleware(authenticate()") {
        end += 1 + src[end + 1..].find('\n')?;
    }
    src.insert_str(end, "\n        .middleware(tenant_guard())");
    Some(src)
}

fn by_hand(by: By) -> String {
    let (state, optional) = match by {
        By::Column => ("", ""),
        By::Database => ("      .state(TenantDatabases::from_env())\n", ".optional()"),
    };
    format!("      use chyabrung::tenancy::*;\n{state}      .middleware(tenancy(\"localhost\", DbResolver::new(db.clone())){optional})   before the sessions\n      .middleware(tenant_guard())   after the sessions")
}

fn migrate_tenants(src: &str, krate: &str) -> Option<String> {
    let old = "        Ok(m) => m.run(&db).await.map(|_| ()),\n";
    let new = format!("        Ok(m) => match m.run(&db).await {{\n            Ok(_) => {krate}::tenants(&db).migrate(&m).await,\n            Err(e) => Err(e),\n        }},\n");
    (src.matches(old).count() == 1).then(|| src.replacen(old, &new, 1))
}

/// A generated test, for an app that only answers on the address of a tenant.
fn visit_a_tenant(src: &str) -> Option<String> {
    if src.contains("\"tenants\"") || !src.contains("TestClient::new(") {
        return None;
    }
    let at = src.find("let db = test_db_with(")?;
    let end = at + src[at..].find(";\n")? + 2;
    let tenant = "    db.table(\"tenants\").insert(&json!({ \"slug\": \"acme\", \"name\": \"Acme\" })).await.unwrap();\n";
    let mut rest = &src[end..];
    let mut out = format!("{}{tenant}", &src[..end]);
    while let Some(at) = rest.find("TestClient::new(") {
        let end = at + end_of_call(&rest[at..])?;
        out.push_str(&rest[..end]);
        out.push_str(".host(\"acme.localhost\")");
        rest = &rest[end..];
    }
    Some(out + rest)
}

/// `source` of a generator, changed when the tenants of this app share a database.
fn shared(source: String, change: impl Fn(&str) -> Option<String>) -> String {
    match of_app() {
        Some(By::Column) => change(&source).unwrap_or(source),
        _ => source,
    }
}

/// A generated model, with the `tenant_id` if the app needs one.
pub fn model(source: String) -> String {
    shared(source, |src| insert_after(src, "\n    pub id: i64,", "\n    pub tenant_id: i64,"))
}

/// A generated migration, with the `tenant_id` if the app needs one.
pub fn migration(source: String) -> String {
    shared(source, |src| insert_after(src, "\n        table.id();", "\n        table.big_integer(\"tenant_id\").index();"))
}

/// A generated test, on the address of a tenant if the app needs one.
pub fn test(source: String) -> String {
    shared(source, visit_a_tenant)
}

/// `chy tenant:create acme [--name "Acme Inc."]`
pub fn create(slug: &str, name: Option<&str>) -> CliResult {
    if !Path::new("Cargo.toml").exists() {
        return Err("no Cargo.toml here: run `chy tenant:create` inside a Chyabrung app".into());
    }
    let name = name.unwrap_or(slug).trim();
    let slug = slug.trim().to_lowercase();
    check_slug(&slug)?;
    if name.is_empty() {
        return Err("the name of a tenant can't be empty".into());
    }
    let by = of_app().ok_or("this app has no tenants yet: run `chy add tenancy` first")?;
    let runtime = crate::db::runtime()?;
    if !runtime.block_on(has_table())? {
        step("the `tenants` table is missing: running your migrations first");
        crate::db::migrate(false)?;
        if !runtime.block_on(has_table())? {
            return Err("there is still no `tenants` table with a `slug`: add a migration for it".into());
        }
    }
    let added = runtime.block_on(add(&slug, name))?;
    match (added, by) {
        (true, _) => ok(&format!("added {slug} to the `tenants` table")),
        (false, By::Column) => return Err(format!("there is a tenant `{slug}` already")),
        (false, By::Database) => println!("  there is a tenant `{slug}` already: looking after its database"),
    }
    if by == By::Database {
        crate::db::migrate_tenant(&slug).map_err(|e| format!("{e}. The tenant is in the table, its database is not ready: fix the problem and run `chy tenant:create {slug}` again"))?;
    }
    let domain = chyabrung_core::config::env_value("APP_DOMAIN").unwrap_or_else(|| "localhost".into());
    match domain.as_str() {
        "localhost" => println!("  open http://{slug}.localhost:{}", port()),
        domain => println!("  open https://{slug}.{domain}"),
    }
    Ok(())
}

fn port() -> String {
    chyabrung_core::config::load_dotenv();
    chyabrung_core::config::env_value("APP_PORT").unwrap_or_else(|| "2007".into())
}

/// It becomes part of an address and of the name of a database.
fn check_slug(slug: &str) -> CliResult {
    let letters = slug.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if slug.is_empty() || slug.len() > 63 || !letters || slug.starts_with('-') || slug.ends_with('-') {
        return Err(format!("`{slug}` can't be part of an address: use letters, digits and `-`, as in `chy tenant:create blue-shop --name \"Blue Shop\"`"));
    }
    if ["www", "app", "api"].contains(&slug) {
        return Err(format!("`{slug}` is kept for your own site: choose another name"));
    }
    Ok(())
}

async fn database() -> CliResult<Db> {
    chyabrung_core::config::load_dotenv();
    Db::try_connect_env().await.map_err(|e| e.message().to_string())
}

async fn has_table() -> CliResult<bool> {
    let db = database().await?;
    let found = db.has_column("tenants", "slug").await.map_err(|e| e.message().to_string());
    db.close().await;
    found
}

/// Whether the tenant is new.
async fn add(slug: &str, name: &str) -> CliResult<bool> {
    let db = database().await?;
    let added = async {
        if db.table("tenants").where_raw("lower(slug) = ?", [slug.into()]).exists().await? {
            return Ok(false);
        }
        let mut row = serde_json::json!({ "slug": slug, "name": name });
        for column in ["created_at", "updated_at"] {
            if db.has_column("tenants", column).await? {
                row[column] = serde_json::json!(chyabrung_core::time::now());
            }
        }
        db.table("tenants").insert(&row).await?;
        Ok::<_, chyabrung_core::Error>(true)
    };
    let added = added.await.map_err(|e| e.message().to_string());
    db.close().await;
    added
}

/// The first migration whose name or text contains this.
fn migration_with(text: &str) -> Option<String> {
    rust_files("migrations").into_iter().find(|file| file.contains(text) || std::fs::read_to_string(file).is_ok_and(|src| src.contains(text)))
}

fn rust_files(folder: &str) -> Vec<String> {
    let Ok(files) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut files: Vec<String> = files.flatten().map(|f| format!("{folder}/{}", f.file_name().to_string_lossy())).filter(|f| f.ends_with(".rs")).collect();
    files.sort();
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unix(file: &str) -> String {
        file.replace("\r\n", "\n")
    }

    fn rust_without_comments(src: &str) {
        syn::parse_file(src).unwrap_or_else(|e| panic!("{e}\n{src}"));
        assert!(!src.replace("://", "").contains("//"), "{src}");
    }

    #[test]
    fn connects_a_new_app() {
        let app = unix(include_str!("../starter/src/lib.rs")).replace("{{app_name}}", "shop");
        let column = connect(&app, By::Column).unwrap();
        rust_without_comments(&column);
        assert!(column.contains("        .state(key.clone())\n        .middleware(tenancy(&domain, DbResolver::new(db.clone())))\n        .middleware(database_sessions(key))\n        .middleware(tenant_guard())\n        .middleware(csrf())"), "{column}");
        assert_eq!(way_of(&column), Some(By::Column));

        let database = connect(&app, By::Database).unwrap();
        rust_without_comments(&database);
        assert!(database.contains(".state(db.clone())\n        .state(TenantDatabases::from_env())") && database.contains(".optional())"), "{database}");
        assert_eq!(way_of(&database), Some(By::Database));
        assert_eq!(way_of(&app), None);
        assert!(connect("fn app() {}", By::Column).is_none());

        let main = migrate_tenants(&unix(include_str!("../starter/src/main.rs")).replace("{{crate_name}}", "shop"), "shop").unwrap();
        rust_without_comments(&main);
        assert!(main.contains("shop::tenants(&db).migrate(&m).await"));
    }

    #[test]
    fn the_login_may_come_before_or_after() {
        let app = unix(include_str!("../starter/src/lib.rs")).replace("{{app_name}}", "shop");
        let login = |src: &str| crate::auth::use_tokens(src, "/api/auth/token").unwrap();
        for by in [By::Column, By::Database] {
            let (before, after) = (connect(&login(&app), by).unwrap(), login(&connect(&app, by).unwrap()));
            for src in [&before, &after] {
                rust_without_comments(src);
                assert!(src.contains(".middleware(database_sessions(key))\n        .middleware(authenticate().jwt(jwt))\n        .middleware(tenant_guard())"), "{src}");
            }
        }
    }

    #[test]
    fn users_belong_to_a_tenant() {
        let user = user_of_a_tenant(&unix(include_str!("../starter/src/models/user.rs"))).unwrap();
        rust_without_comments(&user);
        assert!(user.contains("pub id: i64,\n    pub tenant_id: i64,") && user.contains(".with_name(&self.name).in_this_tenant()\n"), "{user}");
        let long = "struct User {\n    pub id: i64,\n}\nfn identity() {\n    Identity::new(id(1))\n        .with_role(\"a\")\n}\n";
        assert!(user_of_a_tenant(long).unwrap().contains(".with_role(\"a\").in_this_tenant()\n}"));
        for src in [USERS_MIGRATION.to_string(), tenants_table(By::Column), tenants_table(By::Database)] {
            rust_without_comments(&src);
        }
    }

    #[test]
    fn tests_visit_a_tenant() {
        for src in [include_str!("../starter/tests/app.rs"), include_str!("../assets/auth/tests.rs")] {
            let src = visit_a_tenant(&unix(src).replace("{{crate_name}}", "shop").replace("{{app_name}}", "shop")).unwrap();
            rust_without_comments(&src);
            assert_eq!(src.matches("TestClient::new(").count(), src.matches(").host(\"acme.localhost\")").count(), "{src}");
            assert!(src.contains("db.table(\"tenants\")") && visit_a_tenant(&src).is_none());
        }
    }

    #[test]
    fn slugs() {
        for good in ["acme", "blue-shop", "4you"] {
            assert!(check_slug(good).is_ok(), "{good}");
        }
        for bad in ["", "-a", "a-", "a b", "a_b", "a.b", "../x", "a'b", "é", "www", "app", "api", &"a".repeat(64)] {
            assert!(check_slug(bad).is_err(), "{bad}");
        }
    }
}
