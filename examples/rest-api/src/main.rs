use chyabrung::prelude::*;

#[tokio::main]
async fn main() {
    if std::env::var_os("DATABASE_URL").is_none() {
        std::env::set_var("DATABASE_URL", "sqlite://rest-api.db");
    }
    chyabrung::config::load_dotenv();
    let db = Db::connect_env().await;
    if let Err(e) = rest_api::migrator().run(&db).await {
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
    let storage = chyabrung::storage::Storage::local("storage/public", "/storage");
    rest_api::app(db, jwt, storage).listen("0.0.0.0:2007").await;
}
