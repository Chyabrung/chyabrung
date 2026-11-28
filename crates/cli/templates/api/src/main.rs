use chyabrung::prelude::*;

#[tokio::main]
async fn main() {
    chyabrung::config::load_dotenv();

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
    let storage = match chyabrung::storage::Storage::from_env_or_local("storage/public", "/storage") {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };

    {{crate_name}}::app(db, jwt, cache, storage).serve().await;
}
