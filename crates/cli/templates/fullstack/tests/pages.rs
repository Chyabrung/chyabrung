use chyabrung::prelude::*;
use chyabrung_testing::{test_db_with, TestClient};

async fn client() -> TestClient {
    let db = test_db_with(&{{crate_name}}_lib::migrator()).await;
    db.table("todos").insert(&json!({"title": "Learn Chyabrung", "done": false})).await.unwrap();
    TestClient::new({{crate_name}}_lib::app(db, Key::generate()))
}

#[tokio::test]
async fn home_lists_todos_with_layout_and_islands() {
    let c = client().await;
    let res = c.get("/").html().send().await.assert_ok();
    res.clone()
        .assert_see("<title>Todos · {{app_name}}</title>")
        .assert_see("🥁 {{app_name}}")
        .assert_see("Learn Chyabrung")
        .assert_see("leptos-island")
        .assert_see("name=\"_token\"");
}

#[tokio::test]
async fn form_post_with_csrf_and_flash() {
    let c = client().await;
    let page = c.get("/").html().send().await.text();
    let token = page.split("name=\"_token\" value=\"").nth(1).and_then(|s| s.split('"').next()).unwrap().to_string();
    c.post("/todos").form(&[("title", "No token")]).send().await.assert_status(419);
    c.post("/todos").form(&[("title", "Write docs"), ("_token", token.as_str())]).send().await.assert_redirect("/");
    c.get("/").html().send().await.assert_see("Write docs").assert_see("Todo added");
}

#[tokio::test]
async fn server_functions_from_islands() {
    let c = client().await;
    let page = c.get("/").html().send().await.text();
    let token = page.split("name=\"_token\" value=\"").nth(1).and_then(|s| s.split('"').next()).unwrap().to_string();
    c.post("/_chy/fn/add_todo").header("x-csrf-token", &token).json(&json!({"title": "From island"})).send().await
        .assert_ok().assert_json_path("title", "From island");
    c.post("/_chy/fn/add_todo").header("x-csrf-token", &token).json(&json!({"title": "  "})).send().await
        .assert_status(422);
    c.post("/_chy/fn/toggle_todo").header("x-csrf-token", &token).json(&json!({"id": 1})).send().await
        .assert_ok().assert_json_path("done", true);
    c.post("/_chy/fn/open_count").header("x-csrf-token", &token).header("content-type", "application/json").send().await.assert_ok().assert_json(json!(1));
}

#[tokio::test]
async fn dynamic_streaming_and_errors() {
    let c = client().await;
    c.get("/todos/1").html().send().await.assert_ok().assert_see("Learn Chyabrung");
    c.get("/todos/99").html().send().await.assert_not_found().assert_see("not found");
    c.get("/missing").html().send().await.assert_not_found().assert_see("wandered off");
    let html = c.get("/slow").html().send().await.assert_ok().text();
    assert!(html.find("Loading…").unwrap() < html.find("Loaded after 800ms").unwrap());
    c.get("/about").html().send().await.assert_ok().assert_see("name=\"description\"");
}
