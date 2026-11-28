use chyabrung::prelude::*;
use chyabrung::storage::Storage;
use chyabrung_testing::{test_db_with, TestClient};

async fn client() -> (TestClient, tempfile::TempDir) {
    client_with(Mailer::memory("App <app@example.com>")).await
}

async fn client_with(mailer: Mailer) -> (TestClient, tempfile::TempDir) {
    let db = test_db_with(&{{crate_name}}::migrator().expect("read migrations")).await;
    let jwt = Jwt::new(b"test-secret-test-secret-test-secret".to_vec()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let storage = Storage::local(dir.path(), "/storage");
    (TestClient::new({{crate_name}}::app(db, jwt, Cache::memory(), storage).state(mailer)), dir)
}

async fn register(c: &TestClient, email: &str) -> String {
    let res = c
        .post("/api/auth/register")
        .json(&json!({"name": "Ann", "email": email, "password": "secret-password"}))
        .send()
        .await
        .assert_status(201);
    let v: serde_json::Value = res.json();
    assert!(v["user"].get("password_hash").is_none(), "password hash must not leak");
    assert!(v["user"].get("email").is_some(), "UserResource lists the email");
    v["token"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn register_sends_a_welcome_mail() {
    let mailer = Mailer::memory("App <app@example.com>");
    let (c, _d) = client_with(mailer.clone()).await;
    register(&c, "ann@example.com").await;
    let sent = mailer.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].to, ["ann@example.com"]);
    assert_eq!(sent[0].subject, "Welcome, Ann!");
    assert!(sent[0].html.as_deref().unwrap().contains("Welcome, Ann!"));
}

#[tokio::test]
async fn auth_flow() {
    let (c, _d) = client().await;
    c.post("/api/auth/register").json(&json!({"name": "A", "email": "bad", "password": "x"})).send().await
        .assert_invalid("name").assert_invalid("email").assert_invalid("password");
    let token = register(&c, "ann@example.com").await;
    c.post("/api/auth/register").json(&json!({"name": "Ann", "email": "ann@example.com", "password": "secret-password"}))
        .send().await.assert_status(409);
    c.get("/api/me").send().await.assert_unauthorized();
    c.get("/api/me").bearer(&token).send().await.assert_ok().assert_json_path("data.email", "ann@example.com");
    c.post("/api/auth/login").json(&json!({"email": "ann@example.com", "password": "wrong-password"})).send().await
        .assert_unauthorized();
    c.post("/api/auth/login").json(&json!({"email": "ANN@example.com", "password": "secret-password"})).send().await
        .assert_ok().assert_json_path("user.name", "Ann");
}

#[tokio::test]
async fn posts_crud_and_ownership() {
    let (c, _d) = client().await;
    let ann = register(&c, "ann@example.com").await;
    let bob = register(&c, "bob@example.com").await;
    c.post("/api/posts").json(&json!({"title": "Hi", "body": "x"})).send().await.assert_unauthorized();
    let post: serde_json::Value = c
        .post("/api/posts").bearer(&ann).json(&json!({"title": "Hello world", "body": "First!", "published": true}))
        .send().await.assert_status(201).json();
    let id = post["data"]["id"].as_i64().unwrap();
    c.post("/api/posts").bearer(&ann).json(&json!({"title": "Draft post", "body": "wip"})).send().await.assert_status(201);

    c.get("/api/posts").send().await.assert_ok()
        .assert_json_path("meta.total", 1)
        .assert_json_path("data.0.title", "Hello world")
        .assert_json_path("data.0.author.name", "Ann")
        .assert_json_path("links.next", serde_json::Value::Null);
    c.get(&format!("/api/posts/{id}")).send().await.assert_ok().assert_json_path("data.published", true);
    c.get("/api/posts/999").send().await.assert_not_found();

    c.put(&format!("/api/posts/{id}")).bearer(&bob).json(&json!({"title": "Hacked!", "body": "x"})).send().await.assert_forbidden();
    c.put(&format!("/api/posts/{id}")).bearer(&ann).json(&json!({"title": "Hello again", "body": "Edited", "published": true}))
        .send().await.assert_ok().assert_json_path("data.title", "Hello again");
    c.get("/api/stats").send().await.assert_ok().assert_json_path("posts", 2).assert_json_path("users", 2);
    c.delete(&format!("/api/posts/{id}")).bearer(&bob).send().await.assert_forbidden();
    c.delete(&format!("/api/posts/{id}")).bearer(&ann).send().await.assert_status(204);
    c.get("/api/stats").send().await.assert_json_path("posts", 1);
}

#[tokio::test]
async fn upload_and_misc() {
    let (c, _d) = client().await;
    let token = register(&c, "ann@example.com").await;
    let body = "--B\r\nContent-Disposition: form-data; name=\"file\"; filename=\"hi.txt\"\r\nContent-Type: text/plain\r\n\r\nhello file\r\n--B--\r\n";
    let res = c.post("/api/upload").bearer(&token).header("content-type", "multipart/form-data; boundary=B").body(body)
        .send().await.assert_ok();
    let v: serde_json::Value = res.json();
    let url = v["url"].as_str().unwrap();
    assert!(url.starts_with("/storage/uploads/") && url.ends_with(".txt"));
    let html = "--B\r\nContent-Disposition: form-data; name=\"file\"; filename=\"x.html\"\r\nContent-Type: text/html\r\n\r\n<script>alert(1)</script>\r\n--B--\r\n";
    c.post("/api/upload").bearer(&token).header("content-type", "multipart/form-data; boundary=B").body(html)
        .send().await.assert_status(422);
    c.get("/").send().await.assert_ok().assert_header("x-content-type-options", "nosniff").assert_see("chyabrung");
    c.get("/api/nope").send().await.assert_not_found().assert_json_path("error.code", "not_found");
    c.delete("/api/stats").send().await.assert_status(405);
}
