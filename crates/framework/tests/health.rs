//! The built-in health check, `GET /_chy/health`.

use chyabrung::db::Db;
use chyabrung::health::HEALTH_PATH;
use chyabrung::maintenance::{self, DownState, Maintenance};
use chyabrung::prelude::*;
use chyabrung_testing::TestClient;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

async fn closed(_: Request, _: Next) -> Response {
    StatusCode::UNAUTHORIZED.into_response()
}

#[tokio::test]
async fn answers_before_middleware_and_maintenance() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("down");
    maintenance::down(&file, &DownState::default()).unwrap();
    let c = TestClient::new(App::bare().middleware(closed).maintenance(Maintenance::new().file(&file)));
    c.get("/").send().await.assert_status(401);
    c.get(HEALTH_PATH).send().await.assert_ok().assert_json_path("status", "ok").assert_header("cache-control", "no-store");
}

#[tokio::test]
async fn failing_checks_give_503_without_details() {
    let healthy = Arc::new(AtomicBool::new(false));
    let runs = Arc::new(AtomicUsize::new(0));
    let (h, r) = (healthy.clone(), runs.clone());
    let c = TestClient::new(App::bare().health_check("search", move || {
        r.fetch_add(1, Ordering::SeqCst);
        let ok = h.load(Ordering::SeqCst);
        async move {
            if ok {
                Ok(())
            } else {
                Err(Error::internal("secret-host refused"))
            }
        }
    }));
    let res = c.get(HEALTH_PATH).send().await.assert_status(503).assert_json_path("checks.search", "failing");
    assert!(!res.text().contains("secret-host"));
    for _ in 0..20 {
        c.get(HEALTH_PATH).send().await.assert_status(503);
    }
    assert!(runs.load(Ordering::SeqCst) <= 2, "polling reuses the result");

    healthy.store(true, Ordering::SeqCst);
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    c.get(HEALTH_PATH).send().await.assert_ok().assert_json_path("checks.search", "ok");
}

#[tokio::test]
async fn slow_checks_fail() {
    let c = TestClient::new(App::bare().health_check("slow", || async {
        std::future::pending::<()>().await;
        Ok(())
    }));
    c.get(HEALTH_PATH).send().await.assert_status(503).assert_json_path("checks.slow", "failing");
}

#[tokio::test]
async fn the_apps_database_is_checked() {
    Db::set_global(Db::connect("sqlite::memory:").await.unwrap());
    let c = TestClient::new(App::bare());
    c.get(HEALTH_PATH).send().await.assert_ok().assert_json_path("checks.database", "ok");
}
