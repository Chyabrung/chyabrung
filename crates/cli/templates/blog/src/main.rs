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
    // APP_KEY signs session cookies. Missing in development: a random key with a
    // warning. Missing in production: stop, rather than log everyone out on restart.
    let key = match Key::from_env() {
        Ok(k) => k,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    let app = {{crate_name}}::app(db, key);

    // `chy build --static` runs the binary with `--export <dir>`.
    if let Some(dir) = chyabrung::ui::ssg::export_requested() {
        let svc = match app.into_service() {
            Ok(s) => s,
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        };
        match chyabrung::ui::ssg::export(&svc, &{{crate_name}}::static_paths(), &dir).await {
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
