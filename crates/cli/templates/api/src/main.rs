use chyabrung::prelude::*;

#[tokio::main]
async fn main() {
    if std::env::var_os("DATABASE_URL").is_none() {
        std::env::set_var("DATABASE_URL", "sqlite://{{crate_name}}.db");
    }
    chyabrung::config::load_dotenv();
    let db = Db::connect_env().await;
    if let Err(e) = {{crate_name}}::migrator().run(&db).await {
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
    {{crate_name}}::app(db, jwt, cache, storage).listen("0.0.0.0:3000").await;
}
