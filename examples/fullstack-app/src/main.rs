use chyabrung::prelude::*;

#[tokio::main]
async fn main() {
    chyabrung::config::load_dotenv();
    let db = Db::connect_env().await;
    let migrated = match fullstack_app::migrator() {
        Ok(m) => m.run(&db).await.map(|_| ()),
        Err(e) => Err(e),
    };
    if let Err(e) = migrated {
        eprintln!("migrations failed: {e}");
        std::process::exit(1);
    }
    let key = match Key::from_env() {
        Ok(k) => k,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    let app = fullstack_app::app(db, key);

    if let Some(dir) = chyabrung::ssg::export_requested() {
        let svc = match app.into_service() {
            Ok(s) => s,
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        };
        match chyabrung::ssg::export(&svc, &fullstack_app::static_paths(), &dir).await {
            Ok(files) => println!("exported {} pages to {}", files.len(), dir.display()),
            Err(e) => {
                eprintln!("export failed: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    app.serve().await;
}
