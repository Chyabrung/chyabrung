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
    let db = test_db_with(&{{crate_name}}::migrator()).await;
    let queue = Queue::database(db.clone()).await.unwrap();
    Ctx { db, queue, mailer: Mailer::memory("SaaS <hello@example.test>"), key: Key::generate() }
}

/// A client that, like the front end, has loaded a page first: that gives it
/// the `chy_csrf` cookie, which `.csrf()` sends back on POST and DELETE requests.
async fn client(c: &Ctx) -> TestClient {
    let t = TestClient::new({{crate_name}}::app(c.db.clone(), c.queue.clone(), c.key.clone()));
    t.get("/").host("example.test").send().await;
    t
}

async fn signup(c: &TestClient, ws: &str, email: &str) {
    c.post("/api/signup").csrf()
        .host("example.test")
        .json(&json!({"workspace": ws, "company": format!("{ws} inc"), "name": "Owner", "email": email, "password": "password123"}))
        .send()
        .await
        .assert_status(201);
}

#[tokio::test]
async fn signup_queues_welcome_email() {
    let ctx = setup().await;
    let c = client(&ctx).await;
    signup(&c, "acme", "ann@acme.test").await;
    c.post("/api/signup").csrf().host("example.test")
        .json(&json!({"workspace": "Bad Name!", "company": "x", "name": "x", "email": "x@y.z", "password": "password123"}))
        .send().await.assert_invalid("workspace");
    c.post("/api/signup").csrf().host("example.test")
        .json(&json!({"workspace": "acme", "company": "x", "name": "x", "email": "x@y.z", "password": "password123"}))
        .send().await.assert_status(409);

    assert_eq!(ctx.queue.size().await.unwrap(), 1);
    let processed = {{crate_name}}::worker(ctx.queue.clone(), ctx.mailer.clone()).drain().await.unwrap();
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
    let acme = client(&ctx).await;
    let globex = client(&ctx).await;
    signup(&acme, "acme", "ann@acme.test").await;
    signup(&acme, "globex", "gus@globex.test").await;

    acme.get("/").host("acme.example.test").send().await.assert_json_path("workspace", "acme inc");
    acme.get("/api/projects").host("acme.example.test").send().await.assert_unauthorized();
    acme.post("/api/login").csrf().host("acme.example.test").json(&json!({"email": "gus@globex.test", "password": "password123"}))
        .send().await.assert_unauthorized();
    acme.post("/api/login").csrf().host("acme.example.test").json(&json!({"email": "ann@acme.test", "password": "password123"}))
        .send().await.assert_ok().assert_json_path("role", "owner");
    globex.post("/api/login").csrf().host("globex.example.test").json(&json!({"email": "gus@globex.test", "password": "password123"}))
        .send().await.assert_ok();

    acme.post("/api/projects").csrf().host("acme.example.test").json(&json!({"name": "Rocket"})).send().await.assert_status(201);
    globex.post("/api/projects").csrf().host("globex.example.test").json(&json!({"name": "Anvil"})).send().await.assert_status(201);
    acme.get("/api/projects").host("acme.example.test").send().await.assert_json(json!([{"id": 1, "name": "Rocket"}]));
    globex.get("/api/projects").host("globex.example.test").send().await.assert_json(json!([{"id": 2, "name": "Anvil"}]));

    // Acme's session cookie is useless on Globex, and Globex can't delete Acme's project.
    acme.get("/api/projects").host("globex.example.test").send().await.assert_forbidden();
    globex.delete("/api/projects/1").csrf().host("globex.example.test").send().await.assert_not_found();
    acme.get("/nope").host("unknown.example.test").send().await.assert_not_found();
}

#[tokio::test]
async fn roles_and_permissions() {
    let ctx = setup().await;
    let owner = client(&ctx).await;
    let member = client(&ctx).await;
    signup(&owner, "acme", "ann@acme.test").await;
    owner.post("/api/login").csrf().host("acme.example.test").json(&json!({"email": "ann@acme.test", "password": "password123"}))
        .send().await.assert_ok();
    owner.post("/api/members").csrf().host("acme.example.test")
        .json(&json!({"name": "Mo", "email": "mo@acme.test", "password": "password123"}))
        .send().await.assert_status(201);
    owner.get("/api/members").host("acme.example.test").send().await.assert_ok().assert_json_path("1.email", "mo@acme.test");
    owner.post("/api/projects").csrf().host("acme.example.test").json(&json!({"name": "P"})).send().await.assert_status(201);

    member.post("/api/login").csrf().header("x-tenant", "acme").json(&json!({"email": "mo@acme.test", "password": "password123"}))
        .send().await.assert_ok().assert_json_path("role", "member");
    member.get("/api/projects").header("x-tenant", "acme").send().await.assert_ok();
    member.delete("/api/projects/1").csrf().header("x-tenant", "acme").send().await.assert_forbidden();
    member.get("/api/members").header("x-tenant", "acme").send().await.assert_forbidden();
    member.post("/api/members").csrf().header("x-tenant", "acme")
        .json(&json!({"name": "X", "email": "x@acme.test", "password": "password123"}))
        .send().await.assert_forbidden();
    owner.delete("/api/projects/1").csrf().host("acme.example.test").send().await.assert_status(204);
    // Without the token (e.g. a form on another workspace's subdomain) a POST is refused.
    member.post("/api/logout").header("x-tenant", "acme").send().await.assert_status(419);
    member.post("/api/logout").csrf().header("x-tenant", "acme").send().await.assert_status(204);
    member.get("/api/me").header("x-tenant", "acme").send().await.assert_unauthorized();
}
