//! What visitors see in production. The environment is read once per
//! process, so these checks have a file of their own.

use chyabrung::prelude::*;
use chyabrung::ErrorReport;
use chyabrung_testing::TestClient;

async fn broken() -> Result<()> {
    Err(Error::internal("secret message").with_details(json!({ "file": "secret detail" })))
}

async fn expired() -> Result<()> {
    Err(Error::unprocessable("Coupon expired").with_details(json!({ "on": "2024-05-01" })))
}

async fn reported(req: Request, next: Next) -> Response {
    let mut res = next(req).await;
    let details = res.extensions().get::<ErrorReport>().and_then(|r| r.details.clone());
    if details.is_some_and(|d| d["file"] == "secret detail") {
        res.headers_mut().insert("x-reported", chyabrung::http::HeaderValue::from_static("yes"));
    }
    res
}

#[tokio::test]
async fn server_errors_hide_their_message_and_details() {
    std::env::set_var("APP_ENV", "production");
    let views = tempfile::tempdir().unwrap();
    std::fs::create_dir(views.path().join("errors")).unwrap();
    std::fs::write(views.path().join("errors/error.chy.rs"), "{{ status }} {{ message }} {{ details }}").unwrap();
    let routes = |r: &mut Route| {
        r.get("/broken", broken);
        r.get("/expired", expired);
    };
    let own_page = TestClient::new(App::bare().middleware(reported).views(Views::new(views.path())).routes(routes));
    let plain = TestClient::new(App::bare().routes(routes));

    for client in [&own_page, &plain] {
        let api = client.get("/broken").send().await.assert_status(500);
        assert_eq!(
            api.json::<serde_json::Value>(),
            json!({ "error": { "status": 500, "code": "internal_error", "message": "Internal Server Error" } })
        );
        client.get("/broken").html().send().await.assert_status(500).assert_see("Internal Server Error").assert_dont_see("secret");
        client.get("/expired").send().await.assert_json_path("error.details.on", "2024-05-01");
    }
    own_page.get("/broken").send().await.assert_header("x-reported", "yes");
    own_page.get("/expired").html().send().await.assert_see("Coupon expired").assert_see("2024-05-01");
}

#[cfg(feature = "graphql")]
struct Query;

#[cfg(feature = "graphql")]
#[graphql::object]
impl Query {
    async fn broken(&self) -> Result<i64> {
        Err(Error::internal("secret message").with_details(json!({ "file": "secret detail" })))
    }
}

#[cfg(feature = "graphql")]
#[tokio::test]
async fn graphql_hides_its_schema_and_server_errors() {
    std::env::set_var("APP_ENV", "production");
    let client = TestClient::new(App::bare().routes(|route| {
        route.graphql("/graphql", GraphQL::new(Query));
        route.graphql("/public", GraphQL::new(Query).public());
    }));
    let ask = |path: &str, query: &str| client.post(path).json(&json!({ "query": query })).send();
    let broken = ask("/graphql", "{ broken }").await.assert_dont_see("secret");
    broken.assert_json_path("errors.0.extensions.code", "internal_error").assert_see("Internal Server Error");
    ask("/graphql", "{ __schema { queryType { name } } }").await.assert_dont_see("Query\"");
    ask("/graphql", "{ broke }").await.assert_dont_see("broken");
    client.get("/graphql").send().await.assert_status(405);
    ask("/public", "{ __schema { queryType { name } } }").await.assert_json_path("data.__schema.queryType.name", "Query");
    client.get("/public").send().await.assert_ok();
}
