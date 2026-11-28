use chyabrung::jobs::Queue;
use chyabrung::mail::Mailer;
use chyabrung::prelude::*;

#[tokio::main]
async fn main() {
    if std::env::var_os("DATABASE_URL").is_none() {
        std::env::set_var("DATABASE_URL", "sqlite://saas.db");
    }
    chyabrung::config::load_dotenv();
    let db = Db::connect_env().await;
    if let Err(e) = saas_multitenant::migrator().run(&db).await {
        eprintln!("migrations failed: {e}");
        std::process::exit(1);
    }
    let queue = match Queue::database(db.clone()).await {
        Ok(q) => q,
        Err(e) => {
            eprintln!("queue: {e}");
            std::process::exit(1);
        }
    };
    let mailer = match Mailer::from_env() {
        Ok(m) => m,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    let key = Key::from_env().unwrap_or_else(|_| Key::generate());

    // Background worker and scheduler run alongside the web server.
    tokio::spawn(saas_multitenant::worker(queue.clone(), mailer).run_until(chyabrung::shutdown_signal()));
    tokio::spawn(saas_multitenant::scheduler(db.clone()).run_until(chyabrung::shutdown_signal()));

    println!("Try: curl -X POST http://127.0.0.1:2007/signup -H 'content-type: application/json' -d '{{\"workspace\":\"acme\",\"company\":\"Acme\",\"name\":\"Ann\",\"email\":\"ann@acme.test\",\"password\":\"password123\"}}'");
    println!("Then use the X-Tenant: acme header (or acme.localhost:2007) for tenant routes.");
    saas_multitenant::app(db, queue, key).listen("0.0.0.0:2007").await;
}
