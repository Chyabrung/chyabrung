use chyabrung::prelude::*;
use chyabrung_testing::{test_db_with, TestClient};

async fn client() -> TestClient {
    let db = test_db_with(&{{crate_name}}::migrator().unwrap()).await;
    TestClient::new({{crate_name}}::app(db, Key::generate()))
}

#[chyabrung::test]
async fn home_page() {
    let c = client().await;
    c.get("/").html().send().await.assert_ok().assert_see("{{app_name}} is running");
    c.get("/missing").html().send().await.assert_not_found().assert_see("Page not found");
}

#[chyabrung::test]
async fn api_says_hello() {
    let c = client().await;
    c.get("/api/hello").send().await.assert_ok().assert_json_path("message", "Hello from {{app_name}}");
}
