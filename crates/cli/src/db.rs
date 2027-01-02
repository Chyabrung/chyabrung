//! `chy db:migrate`, `db:rollback`, `db:status`, `db:fresh`, `db:refresh`, `db:seed`.

use crate::util::{ok, step, CliResult};
use chyabrung_db::Db;
use std::path::Path;

/// The app's database URL, resolved exactly as the app does it
/// (`DATABASE_URL`, then `DB_CONNECTION` + `DB_*` in `.env`).
pub(crate) fn database_url() -> CliResult<String> {
    chyabrung_core::config::database_url()
}

pub(crate) fn runtime() -> CliResult<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())
}

pub(crate) async fn connect() -> CliResult<Db> {
    let url = database_url()?;
    Db::connect(&url).await.map_err(|e| e.message().to_string())
}

/// Migrations are compiled into the app (`migrations!()`), so the commands
/// build and start it with `CHY_MIGRATE=<cmd>`: its `migrator().run(&db)`
/// performs the command, prints the result and exits.
/// With `tenants` it does so for the database of every tenant instead.
fn run_in_app(cmd: &str, tenants: bool) -> CliResult {
    start_app(cmd, tenants, None)
}

/// Create the database of this new tenant, with its tables.
pub(crate) fn migrate_tenant(slug: &str) -> CliResult {
    start_app("run", true, Some(slug))
}

fn start_app(cmd: &str, tenants: bool, tenant: Option<&str>) -> CliResult {
    let pkg = crate::util::package_name()?;
    step("building the app to run its migrations…");
    let mut c = std::process::Command::new("cargo");
    c.args(["run", "--quiet"]);
    if Path::new("src/main.rs").is_file() {
        c.args(["--bin", &pkg]);
    }
    c.env("CHY_MIGRATE", cmd);
    if tenants {
        c.env("CHY_TENANTS", "1");
    }
    if let Some(slug) = tenant {
        c.env("CHY_TENANT", slug);
    }
    crate::util::run(&mut c).map_err(|_| "the migration command failed (see the messages above)".to_string())
}

/// Apply pending migrations.
pub fn migrate(tenants: bool) -> CliResult {
    run_in_app("run", tenants)
}

/// Roll back batches.
pub fn rollback(steps: u32, tenants: bool) -> CliResult {
    run_in_app(&format!("rollback:{steps}"), tenants)
}

/// Print status.
pub fn status(tenants: bool) -> CliResult {
    run_in_app("status", tenants)
}

/// Commands that delete all data need `--force` when `APP_ENV` is production.
fn check_production(command: &str, force: bool) -> CliResult {
    if crate::util::is_production() && !force {
        return Err(format!("`chy {command}` deletes all data, and APP_ENV is production. Add --force if you are sure"));
    }
    Ok(())
}

/// Drop every table and migrate.
pub fn fresh(force: bool) -> CliResult {
    check_production("db:fresh", force)?;
    run_in_app("fresh", false)
}

/// Roll back every migration and migrate again.
pub fn refresh(force: bool) -> CliResult {
    check_production("db:refresh", force)?;
    run_in_app("refresh", false)
}

/// Run SQL seeds and the optional seed binary.
pub fn seed() -> CliResult {
    runtime()?.block_on(async {
        let db = connect().await?;
        let dir = Path::new("database/seeds");
        if dir.is_dir() {
            let mut files: Vec<_> = std::fs::read_dir(dir)
                .map_err(|e| e.to_string())?
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().map(|e| e == "sql").unwrap_or(false))
                .collect();
            files.sort();
            for f in files {
                let sql = std::fs::read_to_string(&f).map_err(|e| e.to_string())?;
                if sql.lines().all(|l| l.trim().is_empty() || l.trim_start().starts_with("--")) {
                    continue;
                }
                db.execute_script(&sql).await.map_err(|e| format!("{}: {}", f.display(), e.message()))?;
                ok(&format!("seeded {}", f.display()));
            }
            chyabrung_db::seed::count_in_ids(&db).await.map_err(|e| e.message().to_string())?;
        }
        Ok::<_, String>(())
    })?;
    if Path::new("src/bin/seed.rs").is_file() {
        step("running src/bin/seed.rs");
        crate::util::run(std::process::Command::new("cargo").args(["run", "--quiet", "--bin", "seed"]))?;
    }
    Ok(())
}
