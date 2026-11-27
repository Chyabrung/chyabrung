use chyabrung::prelude::*;

#[tokio::main]
async fn main() {
    if std::env::var_os("DATABASE_URL").is_none() {
        std::env::set_var("DATABASE_URL", "sqlite://fullstack.db");
    }
    chyabrung::config::load_dotenv();
    let db = Db::connect_env().await;
    if let Err(e) = fullstack_app::migrator().run(&db).await {
        eprintln!("migrations failed: {e}");
        std::process::exit(1);
    }
    let key = Key::from_env().unwrap_or_else(|_| Key::generate());
    let app = fullstack_app::app(db, key);

    // `chy build --static` runs the binary with `--export <dir>`.
    if let Some(dir) = chyabrung::ui::ssg::export_requested() {
        let paths = fullstack_app::static_paths();
        let result = match app.into_service() {
            Ok(svc) => chyabrung::ui::ssg::export(&svc, &paths, &dir).await.map(|f| f.len()),
            Err(e) => Err(e),
        };
        match result {
            Ok(n) => println!("exported {n} pages to {}", dir.display()),
            Err(e) => {
                eprintln!("export failed: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    app.listen("0.0.0.0:2007").await;
}
