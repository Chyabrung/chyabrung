//! Hello, Chyabrung 🥁
//!
//! Run with `cargo run -p hello` and open http://127.0.0.1:2007,
//! http://127.0.0.1:2007/api/v1/users/1 or /api/v1/users/2.

use chyabrung::prelude::*;

#[derive(Serialize, Deserialize)]
struct User {
    id: i64,
    name: String,
}

async fn home() -> &'static str {
    "Hello from Chyabrung 🥁"
}

async fn show_user(db: Db, Path(id): Path<i64>) -> Result<Json<User>> {
    let user = db.table("users").find(id).await?;
    Ok(Json(user))
}

/// Create and seed the demo table (the example uses an in-memory SQLite
/// database unless DATABASE_URL is set).
async fn prepare(db: &Db) -> Result<()> {
    db.execute("CREATE TABLE IF NOT EXISTS users (id INTEGER PRIMARY KEY, name TEXT NOT NULL)", Vec::<Value>::new())
        .await?;
    if db.table("users").count().await? == 0 {
        db.table("users").insert(&json!({ "id": 1, "name": "Sujan Limbu" })).await?;
        db.table("users").insert(&json!({ "id": 2, "name": "Maya Rai" })).await?;
    }
    Ok(())
}

#[tokio::main]
async fn main() {
    if std::env::var_os("DATABASE_URL").is_none() {
        std::env::set_var("DATABASE_URL", "sqlite::memory:");
    }
    let app = App::new();
    let db = Db::connect_env().await;
    if let Err(e) = prepare(&db).await {
        eprintln!("could not prepare the demo database: {e}");
    }

    app.state(db)
        .middleware(logger())
        .routes(|route| {
            route.get("/", home);
            route.get("/api/v1/users/{id}", show_user);
        })
        .listen("0.0.0.0:2007")
        .await;
}
