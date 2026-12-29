use chyabrung::prelude::*;
use chyabrung_testing::{test_db_with, TestClient};

async fn client() -> TestClient {
    let db = test_db_with(&{{crate_name}}::migrator().unwrap()).await;
    db.table("todos").insert(&json!({ "title": "Learn Chyabrung", "done": false })).await.unwrap();
    TestClient::new({{crate_name}}::app(db, Key::generate()))
}

#[chyabrung::test]
async fn home_lists_todos() {
    let c = client().await;
    c.get("/").html().send().await.assert_ok().assert_see("<title>Todos · {{app_name}}</title>").assert_see("Learn Chyabrung").assert_see("data-rust=");
    c.get("/todos/1").html().send().await.assert_ok().assert_see("Open");
    c.get("/todos/99").html().send().await.assert_not_found();
    c.get("/about").html().send().await.assert_ok().assert_see("id=\"plus\"");
}

#[chyabrung::test]
async fn add_a_todo() {
    let c = client().await;
    c.get("/").html().send().await.assert_ok();
    c.post("/todos").form(&[("title", "No token")]).send().await.assert_status(419);
    c.post("/todos").csrf().form(&[("title", "Write docs")]).send().await.assert_redirect("/");
    c.get("/").html().send().await.assert_see("Write docs").assert_see("Todo added");
}

#[chyabrung::test]
async fn check_a_todo() {
    let c = client().await;
    c.get("/").html().send().await.assert_ok();
    c.put("/api/todos/1").csrf().json(&json!({ "done": true })).send().await.assert_ok().assert_json_path("done", true);
    c.get("/todos/1").html().send().await.assert_see("Done");
}
