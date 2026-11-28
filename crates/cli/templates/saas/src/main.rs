use chyabrung::jobs::Queue;
use chyabrung::mail::Mailer;
use chyabrung::prelude::*;

#[tokio::main]
async fn main() {
    chyabrung::config::load_dotenv();
    let db = Db::connect_env().await;
    if let Err(e) = {{crate_name}}::migrator().run(&db).await {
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
    let mailer = Mailer::from_env().unwrap_or_else(|_| Mailer::log("hello@example.com"));
    // APP_KEY signs session cookies. Missing in development: a random key with a
    // warning. Missing in production: stop, rather than log everyone out on restart.
    let key = match Key::from_env() {
        Ok(k) => k,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };

    // Background worker and scheduler run alongside the web server.
    tokio::spawn({{crate_name}}::worker(queue.clone(), mailer).run_until(chyabrung::shutdown_signal()));
    tokio::spawn({{crate_name}}::scheduler(db.clone()).run_until(chyabrung::shutdown_signal()));

    println!("Try: curl -X POST http://127.0.0.1:2007/api/signup -H 'content-type: application/json' -d '{{\"workspace\":\"acme\",\"company\":\"Acme\",\"name\":\"Ann\",\"email\":\"ann@acme.test\",\"password\":\"password123\"}}'");
    println!("Then use the X-Tenant: acme header (or acme.localhost:2007) for tenant routes.");
    {{crate_name}}::app(db, queue, key).serve().await;   // host and port from chyabrung.toml (APP_HOST / APP_PORT override)
}
