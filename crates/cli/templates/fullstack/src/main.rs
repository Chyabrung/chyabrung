use chyabrung::prelude::*;

#[tokio::main]
async fn main() {
    chyabrung::config::load_dotenv();
    let db = Db::connect_env().await;
    if let Err(e) = {{crate_name}}_lib::migrator().run(&db).await {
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
    let app = {{crate_name}}_lib::app(db, key);

    if let Some(dir) = chyabrung::ui::ssg::export_requested() {
        let svc = match app.into_service() {
            Ok(s) => s,
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        };
        match chyabrung::ui::ssg::export(&svc, &{{crate_name}}_lib::static_paths(), &dir).await {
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
