use chyabrung::jobs::Queue;
use chyabrung::mail::Mailer;
use chyabrung::prelude::*;
use chyabrung_testing::{test_db_with, TestClient};

struct Ctx {
    db: Db,
    queue: Queue,
    mailer: Mailer,
    key: Key,
}

async fn setup() -> Ctx {
    let db = test_db_with(&saas_multitenant::migrator()).await;
    let queue = Queue::database(db.clone()).await.unwrap();
    Ctx { db, queue, mailer: Mailer::memory("SaaS <hello@example.test>"), key: Key::generate() }
}

fn client(c: &Ctx) -> TestClient {
    TestClient::new(saas_multitenant::app(c.db.clone(), c.queue.clone(), c.key.clone()))
}

async fn signup(c: &TestClient, ws: &str, email: &str) {
    c.post("/signup")
        .host("example.test")
        .json(&json!({"workspace": ws, "company": format!("{ws} inc"), "name": "Owner", "email": email, "password": "password123"}))
        .send()
        .await
        .assert_status(201);
}

#[tokio::test]
async fn signup_queues_welcome_email() {
    let ctx = setup().await;
    let c = client(&ctx);
    signup(&c, "acme", "ann@acme.test").await;
    c.post("/signup").host("example.test")
        .json(&json!({"workspace": "Bad Name!", "company": "x", "name": "x", "email": "x@y.z", "password": "password123"}))
        .send().await.assert_invalid("workspace");
    c.post("/signup").host("example.test")
        .json(&json!({"workspace": "acme", "company": "x", "name": "x", "email": "x@y.z", "password": "password123"}))
        .send().await.assert_status(409);

    assert_eq!(ctx.queue.size().await.unwrap(), 1);
    let processed = saas_multitenant::worker(ctx.queue.clone(), ctx.mailer.clone()).drain().await.unwrap();
    assert_eq!(processed, 1);
    let sent = ctx.mailer.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].to, vec!["ann@acme.test"]);
    assert_eq!(sent[0].subject, "Welcome to Chyabrung SaaS, Owner!");
    assert!(sent[0].html.as_deref().unwrap().contains("acme.example.test"));
}

#[tokio::test]
async fn tenants_are_isolated() {
    let ctx = setup().await;
    let acme = client(&ctx);
    let globex = client(&ctx);
    signup(&acme, "acme", "ann@acme.test").await;
    signup(&acme, "globex", "gus@globex.test").await;

    acme.get("/").host("acme.example.test").send().await.assert_json_path("workspace", "acme inc");
    acme.get("/projects").host("acme.example.test").send().await.assert_unauthorized();
    acme.post("/login").host("acme.example.test").json(&json!({"email": "gus@globex.test", "password": "password123"}))
        .send().await.assert_unauthorized();
    acme.post("/login").host("acme.example.test").json(&json!({"email": "ann@acme.test", "password": "password123"}))
        .send().await.assert_ok().assert_json_path("role", "owner");
    globex.post("/login").host("globex.example.test").json(&json!({"email": "gus@globex.test", "password": "password123"}))
        .send().await.assert_ok();

    acme.post("/projects").host("acme.example.test").json(&json!({"name": "Rocket"})).send().await.assert_status(201);
    globex.post("/projects").host("globex.example.test").json(&json!({"name": "Anvil"})).send().await.assert_status(201);
    acme.get("/projects").host("acme.example.test").send().await.assert_json(json!([{"id": 1, "name": "Rocket"}]));
    globex.get("/projects").host("globex.example.test").send().await.assert_json(json!([{"id": 2, "name": "Anvil"}]));

    // Acme's session cookie is useless on Globex, and Globex can't delete Acme's project.
    acme.get("/projects").host("globex.example.test").send().await.assert_forbidden();
    globex.delete("/projects/1").host("globex.example.test").send().await.assert_not_found();
    acme.get("/nope").host("unknown.example.test").send().await.assert_not_found();
}

#[tokio::test]
async fn roles_and_permissions() {
    let ctx = setup().await;
    let owner = client(&ctx);
    let member = client(&ctx);
    signup(&owner, "acme", "ann@acme.test").await;
    owner.post("/login").host("acme.example.test").json(&json!({"email": "ann@acme.test", "password": "password123"}))
        .send().await.assert_ok();
    owner.post("/members").host("acme.example.test")
        .json(&json!({"name": "Mo", "email": "mo@acme.test", "password": "password123"}))
        .send().await.assert_status(201);
    owner.get("/members").host("acme.example.test").send().await.assert_ok().assert_json_path("1.email", "mo@acme.test");
    owner.post("/projects").host("acme.example.test").json(&json!({"name": "P"})).send().await.assert_status(201);

    member.post("/login").header("x-tenant", "acme").json(&json!({"email": "mo@acme.test", "password": "password123"}))
        .send().await.assert_ok().assert_json_path("role", "member");
    member.get("/projects").header("x-tenant", "acme").send().await.assert_ok();
    member.delete("/projects/1").header("x-tenant", "acme").send().await.assert_forbidden();
    member.get("/members").header("x-tenant", "acme").send().await.assert_forbidden();
    member.post("/members").header("x-tenant", "acme")
        .json(&json!({"name": "X", "email": "x@acme.test", "password": "password123"}))
        .send().await.assert_forbidden();
    owner.delete("/projects/1").host("acme.example.test").send().await.assert_status(204);
    member.post("/logout").header("x-tenant", "acme").send().await.assert_status(204);
    member.get("/me").header("x-tenant", "acme").send().await.assert_unauthorized();
}
