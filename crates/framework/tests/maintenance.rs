//! Maintenance mode (`chy down` / `chy up`).

use chyabrung::auth::{has_role, Identity};
use chyabrung::maintenance::{self, DownState, Maintenance};
use chyabrung::prelude::*;
use chyabrung_testing::TestClient;

/// Stands in for `authenticate()`: `x-role: admin` logs in as an admin.
async fn fake_auth(mut req: Request, next: Next) -> Response {
    if let Some(role) = req.header("x-role").map(str::to_owned) {
        req.extensions_mut().insert(Identity::new("1").with_role(role));
    }
    next(req).await
}

#[tokio::test]
async fn down_page_bypass_admins_and_up() {
    let file = std::env::temp_dir().join(format!("chy-maintenance-test-{}", std::process::id())).join("down");
    let app = App::bare()
        .middleware(fake_auth)
        .maintenance(Maintenance::new().file(&file).allow(has_role("admin")).except("/health"))
        .routes(|route| {
            route.get("/", || async { "home" });
            route.get("/health", || async { "ok" });
        });
    let c = TestClient::new(app);

    c.get("/").send().await.assert_ok().assert_see("home");

    maintenance::down(
        &file,
        &DownState { message: Some("Upgrading the database.".into()), retry: Some(120), secret: Some("let-me-in".into()), ..Default::default() },
    )
    .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await; // the state is cached for a second

    // Browsers get the page, API clients JSON, both with Retry-After.
    c.get("/").html().send().await.assert_status(503).assert_see("Back soon").assert_see("Upgrading the database.").assert_header("retry-after", "120");
    c.get("/nowhere").send().await.assert_status(503).assert_json_path("error.code", "maintenance");
    // Exceptions and admins get through.
    c.get("/health").send().await.assert_ok();
    c.get("/").header("x-role", "admin").send().await.assert_ok();
    c.get("/").header("x-role", "user").send().await.assert_status(503);
    // A wrong secret is just another blocked path; the right one sets the bypass cookie.
    c.get("/let-me-out").send().await.assert_status(503);
    c.get("/let-me-in").send().await.assert_status(302).assert_header("location", "/");
    assert_eq!(c.cookie(maintenance::BYPASS_COOKIE).as_deref(), Some("let-me-in"));
    c.get("/").send().await.assert_ok().assert_see("home");

    assert!(maintenance::up(&file).unwrap());
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    TestClient::new(App::bare().maintenance(Maintenance::new().file(&file)).routes(home))
        .get("/")
        .send()
        .await
        .assert_ok();
}

#[tokio::test]
async fn bare_apps_ignore_the_file() {
    // `App::bare()` (tests) has no maintenance check unless asked for.
    let c = TestClient::new(App::bare().routes(home));
    c.get("/").send().await.assert_ok();
}

fn home(route: &mut Route) {
    route.get("/", || async { "home" });
}
