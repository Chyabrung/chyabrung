//! Models without `&db`: `Note::find(id)`, `note.save()`.

use chyabrung::prelude::*;
use chyabrung::tenancy::{tenancy, StaticResolver, Tenant, TenantDatabases};
use chyabrung_testing::TestClient;

#[derive(Debug, Clone, Serialize, Deserialize, Model)]
#[model(timestamps)]
struct Note {
    id: i64,
    body: String,
    created_at: Option<String>,
    updated_at: Option<String>,
}

async fn notes_db(seed: &str) -> Db {
    let db = Db::memory().await.unwrap();
    db.execute(
        "CREATE TABLE notes (id INTEGER PRIMARY KEY AUTOINCREMENT, body TEXT NOT NULL, created_at TEXT, updated_at TEXT)",
        Vec::<Value>::new(),
    )
    .await
    .unwrap();
    Note::on(&db).create(&json!({ "body": seed })).await.unwrap();
    db
}

/// Handlers with no `db: Db` argument at all.
fn app(db: Db) -> App {
    App::bare()
        .state(db)
        .routes(|route| {
            route.get("/notes/{id}", |Path(id): Path<i64>| async move { Note::find(id).await.map(|n| n.body) });
            route.post("/notes", |Json(v): Json<serde_json::Value>| async move {
                let mut note = Note::create(&v).await?;
                note.body = format!("{} (edited)", note.body);
                note.save().await?;
                Ok::<_, Error>(Json(note.refresh().await?))
            });
            route.get("/count", || async { Note::query().count().await.map(|n| n.to_string()) });
        })
}

#[tokio::test]
async fn each_app_uses_its_own_database() {
    // Two apps with different databases, requests interleaved on one runtime.
    let a = TestClient::new(app(notes_db("from A").await));
    let b = TestClient::new(app(notes_db("from B").await));
    let (ra, rb) = tokio::join!(a.get("/notes/1").send(), b.get("/notes/1").send());
    ra.assert_ok().assert_see("from A");
    rb.assert_ok().assert_see("from B");

    a.post("/notes").json(&json!({"body": "new"})).send().await.assert_ok().assert_json_path("body", "new (edited)");
    a.get("/count").send().await.assert_see("2");
    b.get("/count").send().await.assert_see("1");
    a.get("/notes/99").send().await.assert_not_found();
}

#[tokio::test]
async fn explicit_database_and_scope() {
    let db = notes_db("first").await;
    // Explicit: works anywhere, no setup.
    let n = Note::on(&db).find(1).await.unwrap();
    assert_eq!(n.body, "first");
    let mut n = Note::on(&db).create(&json!({"body": "second"})).await.unwrap();
    n.body = "second!".into();
    n.save_on(&db).await.unwrap();
    assert_eq!(n.refresh_on(&db).await.unwrap().body, "second!");

    // Scoped: the short form outside a request (tests, background tasks).
    let total = db
        .scope(async {
            let n = Note::create(&json!({"body": "third"})).await.unwrap();
            n.delete().await.unwrap();
            Note::all().await.unwrap().len()
        })
        .await;
    assert_eq!(total, 2);
}

#[tokio::test]
async fn transactions_capture_model_calls() {
    let db = notes_db("keep").await;
    // Inside `transaction`, `Note::create` uses the transaction: rolled back together.
    let r: Result<()> = db
        .transaction(|_tx| async {
            Note::create(&json!({"body": "rolled back"})).await?;
            Err(Error::bad_request("abort"))
        })
        .await;
    assert!(r.is_err());
    assert_eq!(Note::on(&db).count().await.unwrap(), 1);

    db.transaction(|_tx| async {
        Note::create(&json!({"body": "committed"})).await?;
        Ok(())
    })
    .await
    .unwrap();
    assert_eq!(Note::on(&db).count().await.unwrap(), 2);
}

#[tokio::test]
async fn missing_database_explains_itself() {
    // A fresh thread with no request, scope or (in this test binary) global default.
    let err = std::thread::spawn(|| {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(Note::find(1)).unwrap_err()
    })
    .join()
    .unwrap();
    assert!(err.message().contains("No database"), "{}", err.message());
}

#[tokio::test]
async fn tenant_databases_are_used_by_models() {
    let dir = std::env::temp_dir().join(format!("chy-tenants-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let template = format!("sqlite://{}/{{tenant}}.db", dir.display().to_string().replace('\\', "/"));
    let dbs = TenantDatabases::new(template);
    for slug in ["acme", "globex"] {
        let t = Tenant::new(slug, slug, slug);
        let db = dbs.get(&t).await.unwrap();
        db.execute(
            "CREATE TABLE IF NOT EXISTS notes (id INTEGER PRIMARY KEY AUTOINCREMENT, body TEXT NOT NULL, created_at TEXT, updated_at TEXT)",
            Vec::<Value>::new(),
        )
        .await
        .unwrap();
        db.execute("DELETE FROM notes", Vec::<Value>::new()).await.unwrap();
        Note::on(&db).create(&json!({"body": format!("{slug} note")})).await.unwrap();
    }
    let resolver = StaticResolver::new().tenant(Tenant::new("acme", "acme", "Acme")).tenant(Tenant::new("globex", "globex", "Globex"));
    let c = TestClient::new(
        App::bare()
            .state(notes_db("central").await)
            .state(dbs)
            .middleware(tenancy("example.com", resolver))
            .routes(|route| {
                route.get("/", || async { Note::find(1).await.map(|n| n.body) });
            }),
    );
    c.get("/").host("acme.example.com").send().await.assert_ok().assert_see("acme note");
    c.get("/").host("globex.example.com").send().await.assert_ok().assert_see("globex note");
}
