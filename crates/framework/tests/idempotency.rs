use chyabrung::prelude::*;
use chyabrung::task;
use chyabrung_testing::{freeze_time, travel, TestClient};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Default)]
struct Orders(Arc<AtomicU32>);

impl Orders {
    fn add(&self) -> u32 {
        self.0.fetch_add(1, Ordering::SeqCst) + 1
    }
    fn count(&self) -> u32 {
        self.0.load(Ordering::SeqCst)
    }
}

async fn store(State(orders): State<Orders>) -> Response {
    let mut res = (StatusCode::CREATED, Json(json!({ "order": orders.add() }))).into_response();
    res.headers_mut().insert("x-order", "yes".parse().unwrap());
    res.headers_mut().insert("set-cookie", "secret=1".parse().unwrap());
    res
}

async fn slow(State(orders): State<Orders>) -> String {
    tokio::time::sleep(Duration::from_millis(200)).await;
    Cache::put("in background", true, 1.hours()).await.unwrap();
    format!("order {}", orders.add())
}

async fn fails_once(State(orders): State<Orders>) -> Result<&'static str> {
    match orders.add() {
        1 => Err(Error::unavailable("The bank is closed")),
        _ => Ok("paid"),
    }
}

async fn binary(State(orders): State<Orders>) -> Vec<u8> {
    vec![0, 159, 146, 150, orders.add() as u8]
}

async fn large(State(orders): State<Orders>) -> String {
    orders.add();
    "x".repeat(2 * 1024 * 1024)
}

fn app() -> (TestClient, Orders) {
    let orders = Orders::default();
    let app = App::bare().state(orders.clone()).routes(|route| {
        route.middleware(idempotency()).group(|route| {
            route.post("/orders", store);
            route.get("/orders", store);
            route.post("/slow", slow);
            route.post("/pay", fails_once);
            route.post("/binary", binary);
            route.post("/large", large);
        });
        route.post("/strict", store).middleware(idempotency().required().keep_for(1.minutes()));
    });
    (TestClient::new(app), orders)
}

#[chyabrung::test]
async fn a_repeat_gets_the_first_answer() {
    let (c, orders) = app();
    let send = || c.post("/orders").header("Idempotency-Key", "a").json(&json!({ "book": 1 })).send();
    let first = send().await.assert_status(201);
    assert_eq!(first.header("idempotent-replayed"), None);
    let again = send().await.assert_status(201).assert_json(json!({ "order": 1 }));
    let again = again.assert_header("idempotent-replayed", "true").assert_header("x-order", "yes");
    assert_eq!(again.header("set-cookie"), None);
    assert_eq!(orders.count(), 1);

    c.post("/orders").header("Idempotency-Key", "b").json(&json!({ "book": 1 })).send().await.assert_json(json!({ "order": 2 }));
    c.post("/orders").send().await.assert_json(json!({ "order": 3 }));
    c.post("/orders").send().await.assert_json(json!({ "order": 4 }));
    c.get("/orders").header("Idempotency-Key", "a").send().await.assert_json(json!({ "order": 5 }));
}

#[chyabrung::test]
async fn a_key_belongs_to_one_request() {
    let (c, orders) = app();
    let send = |path: &str, book: i32| c.post(path).header("Idempotency-Key", "a").json(&json!({ "book": book })).send();
    send("/orders", 1).await.assert_status(201);
    send("/orders", 2).await.assert_status(422).assert_see("idempotency_key_reused");
    send("/binary", 1).await.assert_status(422);
    assert_eq!(orders.count(), 1);
}

#[chyabrung::test]
async fn a_key_belongs_to_one_client() {
    let (c, orders) = app();
    let send = || c.post("/orders").header("Idempotency-Key", "a");
    send().acting_as(Identity::new("1")).send().await.assert_json(json!({ "order": 1 }));
    send().acting_as(Identity::new("2")).send().await.assert_json(json!({ "order": 2 }));
    send().acting_as(Identity::new("1")).with_ip([203, 0, 113, 9]).send().await.assert_json(json!({ "order": 1 }));
    send().with_ip([203, 0, 113, 7]).send().await.assert_json(json!({ "order": 3 }));
    send().with_ip([203, 0, 113, 8]).send().await.assert_json(json!({ "order": 4 }));
    send().bearer("one").send().await.assert_json(json!({ "order": 5 }));
    send().bearer("two").send().await.assert_json(json!({ "order": 6 }));
    assert_eq!(orders.count(), 6);
}

#[chyabrung::test]
async fn a_repeat_during_the_first_is_refused() {
    let (c, orders) = app();
    let send = || c.post("/slow").header("Idempotency-Key", "a").send();
    let (one, two) = task::join!(send(), send());
    let (done, refused) = if one.text().starts_with("order") { (one, two) } else { (two, one) };
    done.assert_ok();
    refused.assert_status(409).assert_header("retry-after", "1").assert_see("idempotency_in_progress");
    send().await.assert_ok().assert_see("order 1");
    assert_eq!(orders.count(), 1);
}

#[chyabrung::test]
async fn the_work_goes_on_when_the_client_hangs_up() {
    let (c, orders) = app();
    let send = || c.post("/slow").header("Idempotency-Key", "a").send();
    assert!(tokio::time::timeout(Duration::from_millis(50), send()).await.is_err());
    send().await.assert_status(409);
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(20)).await;
        if orders.count() == 1 {
            break;
        }
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    send().await.assert_ok().assert_see("order 1").assert_header("idempotent-replayed", "true");
    assert_eq!(orders.count(), 1);
    assert!(Cache::has("in background").await.unwrap());
}

#[chyabrung::test]
async fn a_failed_request_may_be_tried_again() {
    let (c, orders) = app();
    let send = || c.post("/pay").header("Idempotency-Key", "a").send();
    send().await.assert_status(503);
    send().await.assert_ok().assert_see("paid");
    send().await.assert_ok().assert_header("idempotent-replayed", "true");
    assert_eq!(orders.count(), 2);
}

#[chyabrung::test]
async fn keys_can_be_required_and_expire() {
    freeze_time();
    let (c, _) = app();
    let send = |key: &str| c.post("/strict").header("Idempotency-Key", key).send();
    c.post("/strict").send().await.assert_status(400).assert_see("idempotency_key_missing");
    send("").await.assert_status(400).assert_see("idempotency_key_invalid");
    send(&"k".repeat(256)).await.assert_status(400);
    send("a").await.assert_json(json!({ "order": 1 }));
    travel(59.seconds());
    send("a").await.assert_json(json!({ "order": 1 }));
    travel(2.seconds());
    send("a").await.assert_json(json!({ "order": 2 }));
}

#[chyabrung::test]
async fn files_and_large_answers() {
    let (c, orders) = app();
    let binary = || c.post("/binary").header("Idempotency-Key", "a").send();
    let first = binary().await.assert_ok();
    assert_eq!(binary().await.assert_header("idempotent-replayed", "true").body, first.body);

    let large = || c.post("/large").header("Idempotency-Key", "b").send();
    assert_eq!(large().await.assert_ok().body.len(), 2 * 1024 * 1024);
    large().await.assert_status(409).assert_see("idempotency_answer_not_kept");
    assert_eq!(orders.count(), 2);
}

#[chyabrung::test]
async fn the_same_form_with_another_boundary_is_the_same_request() {
    let (c, orders) = app();
    let send = |boundary: &str, title: &str| {
        let body = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\n{title}\r\n--{boundary}--\r\n");
        c.post("/orders")
            .header("Idempotency-Key", "a")
            .header("content-type", &format!("multipart/form-data; boundary={boundary}"))
            .body(body)
            .send()
    };
    send("first", "Hi").await.assert_status(201);
    send("second", "Hi").await.assert_status(201).assert_header("idempotent-replayed", "true");
    send("third", "Bye").await.assert_status(422);
    assert_eq!(orders.count(), 1);
}

/// The boundary is compared with the body at every byte, and clients choose it.
#[chyabrung::test]
async fn a_huge_boundary_does_not_keep_the_server_busy() {
    let (c, orders) = app();
    let boundary = format!("{}b", "a".repeat(300 * 1024));
    let started = std::time::Instant::now();
    c.post("/orders")
        .header("Idempotency-Key", "a")
        .header("content-type", &format!("multipart/form-data; boundary={boundary}"))
        .body("a".repeat(1024 * 1024))
        .send()
        .await
        .assert_status(201);
    assert!(started.elapsed() < Duration::from_secs(3), "took {:?}", started.elapsed());
    assert_eq!(orders.count(), 1);
}
