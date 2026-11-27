//! Starts the app: loads `.env`, connects the database, runs migrations and
//! serves on the host and port from `chyabrung.toml`. You rarely need to edit this.

use chyabrung::prelude::*;

#[tokio::main]
async fn main() {
    chyabrung::config::load_dotenv();
    if std::env::var_os("DATABASE_URL").is_none() {
        std::env::set_var("DATABASE_URL", "sqlite://{{crate_name}}.db");
    }

    let db = Db::connect_env().await;
    let migrated = match {{crate_name}}::migrator() {
        Ok(m) => m.run(&db).await.map(|_| ()),
        Err(e) => Err(e),
    };
    if let Err(e) = migrated {
        eprintln!("migrations failed: {e}");
        std::process::exit(1);
    }

    let jwt = match Jwt::from_env() {
        Ok(j) => j,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    let cache = Cache::from_env().await.unwrap_or_else(|_| Cache::memory());
    let storage = chyabrung::storage::Storage::local("storage/public", "/storage");

    // Host and port come from chyabrung.toml (APP_HOST / APP_PORT override them).
    {{crate_name}}::app(db, jwt, cache, storage).serve().await;
}
