use chyabrung::prelude::*;
use chyabrung_testing::{test_db_with, TestClient};

async fn client() -> TestClient {
    let db = test_db_with(&{{crate_name}}::migrator().unwrap()).await;
    TestClient::new({{crate_name}}::app(db, Key::generate()))
}

#[chyabrung::test]
async fn write_and_read_a_post() {
    let c = client().await;
    c.get("/").html().send().await.assert_ok().assert_see("No posts yet");
    let form = c.get("/posts/new").html().send().await.assert_ok().text();
    let token = form.split("name=\"_token\" value=\"").nth(1).and_then(|s| s.split('"').next()).unwrap().to_string();
    c.post("/posts")
        .form(&[("title", "Hello World"), ("body", "First post"), ("_token", token.as_str())])
        .send()
        .await
        .assert_redirect("/posts/hello-world");
    c.get("/posts/hello-world").html().send().await.assert_ok().assert_see("First post");
    c.get("/").html().send().await.assert_see("Hello World");
    c.get("/api/posts").send().await.assert_ok().assert_see("Hello World");
    c.get("/api/posts/hello-world").send().await.assert_ok().assert_see("First post");
    c.get("/api/posts/missing").send().await.assert_not_found();
    c.get("/posts/missing").html().send().await.assert_not_found();
}

#[chyabrung::test]
async fn invalid_post_goes_back_to_the_form() {
    let c = client().await;
    c.get("/posts/new").html().send().await.assert_ok();
    c.post("/posts")
        .html()
        .csrf()
        .header("host", "blog.test")
        .header("referer", "http://blog.test/posts/new")
        .form(&[("title", "Keep me"), ("body", "")])
        .send()
        .await
        .assert_redirect("/posts/new");
    c.get("/posts/new").html().send().await.assert_see("The body field is required.").assert_see("value=\"Keep me\"");
    c.get("/posts/new").html().send().await.assert_dont_see("field is required");
}

#[test]
fn slugs() {
    assert_eq!({{crate_name}}::slugify("Hello, World! 2024"), "hello-world-2024");
}
