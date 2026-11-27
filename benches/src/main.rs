//! Runs Chyabrung on :3001 and Axum on :3002 with identical routes for
//! HTTP load testing with `oha` (see `benches/load.sh` / `benches/load.ps1`).
//!
//! Build with `--release`!

#[tokio::main]
async fn main() {
    let chy = tokio::spawn(async {
        chyabrung_benches::chyabrung_app().listen("127.0.0.1:3001").await;
    });
    let ax = tokio::spawn(async {
        let listener = match tokio::net::TcpListener::bind("127.0.0.1:3002").await {
            Ok(l) => l,
            Err(e) => {
                eprintln!("axum bind failed: {e}");
                return;
            }
        };
        println!("axum listening on http://127.0.0.1:3002");
        if let Err(e) = axum::serve(listener, chyabrung_benches::axum_app()).await {
            eprintln!("axum error: {e}");
        }
    });
    println!("chyabrung on http://127.0.0.1:3001 — Ctrl-C to stop");
    let _ = tokio::join!(chy, ax);
}
