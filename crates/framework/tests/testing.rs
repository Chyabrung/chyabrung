//! `chyabrung-testing` itself: databases, snapshots, load tests, WebSockets
//! and a real browser. The browser tests are skipped without Chrome or Edge,
//! unless `CHROME_PATH` is set.

use chyabrung::prelude::*;
use chyabrung::ws::Message;
use chyabrung_testing::{
    assert_snapshot, test_db, test_db_on, test_db_with, travel, TestClient, TestFile,
};
use std::collections::HashMap;
use std::panic::AssertUnwindSafe;
use std::time::Duration;

fn migrator() -> Migrator {
    Migrator::new().add(
        "1_create_notes",
        |schema| {
            schema.create("notes", |table| {
                table.id();
                table.string("title");
            });
        },
        |schema| schema.drop_if_exists("notes"),
    )
}

const FORM: &str = r#"<!doctype html><html lang="en"><head><title>Form</title></head><body>
<h1>New note</h1>
<form method="post" action="/form" enctype="multipart/form-data">
  <label>Title <input name="title" value="old"></label>
  <label for="day">Day</label> <input type="date" id="day" name="day">
  <label>Colour <select name="colour"><option value="r">Red</option><option value="b">Blue</option></select></label>
  <label><input type="radio" name="size" value="s"> Small</label>
  <label><input type="radio" name="size" value="l"> Large</label>
  <label><input type="checkbox" name="agree"> I agree</label>
  <label><input type="checkbox" name="news" checked> News</label>
  <label>Photo <input type="file" name="photo"></label>
  <button>Save</button>
</form>
<p id="later" hidden>Here now</p>
<button type="button" onclick="setTimeout(() => later.hidden = false, 300)">Show</button>
<button type="button" onclick="if (confirm('Sure?')) later.textContent = 'Confirmed', later.hidden = false">Ask</button>
</body></html>"#;

const BAD: &str = r#"<!doctype html><html><head></head><body>
<img src="data:,"  width="9" height="9"><input name="q"><button></button><b id="x">1</b><b id="x">2</b>
<div style="position:fixed;inset:0"></div><button>Behind</button>
<script>console.error("Oh no", 7); missing()</script></body></html>"#;

async fn save(mut form: Multipart) -> Result<Html<String>> {
    let mut parts = Vec::new();
    while let Some(field) = form.next_field().await? {
        let name = field.name().unwrap_or_default().to_string();
        let file = field.file_name().map(String::from);
        let bytes = field.bytes().await?;
        parts.push(match file {
            Some(file) => format!("{name}={file}:{}", bytes.len()),
            None => format!("{name}={}", String::from_utf8_lossy(&bytes)),
        });
    }
    Ok(Html(format!("<p>{}</p>", parts.join(" "))))
}

async fn chat(ws: WebSocketUpgrade, headers: Headers) -> Response {
    let cookies = headers.get("cookie").unwrap_or_default().to_string();
    ws.on_upgrade(|mut socket| async move {
        let _ = socket.send_json(&json!({ "cookies": cookies })).await;
        while let Some(Ok(Message::Text(text))) = socket.recv().await {
            if text.as_str() == "bye" {
                return;
            }
            let _ = socket.send_text(format!("echo: {text}")).await;
        }
    })
}

fn app() -> App {
    App::bare().routes(|route| {
        route.get("/form", || async { Html(FORM) });
        route.post("/form", save);
        route.get("/bad", || async { Html(BAD) });
        route.get("/login", || async { ([("set-cookie", "who=ann; Path=/")], "ok") });
        route.get("/who", |headers: Headers| async move {
            headers.get("cookie").unwrap_or("nobody").to_string()
        });
        route.get("/year", || async { now().format("%Y").to_string() });
        route.get("/note", || async { Json(json!({ "id": now_nanos(), "title": "Milk", "tags": [{ "id": now_nanos(), "name": "a" }] })) });
        route.get("/broken", || async { Err::<(), _>(Error::not_found("No such thing")) });
        route.get("/chat", chat);
    })
}

fn now_nanos() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos()
}

/// The message of the panic of `test`.
async fn failure<F: std::future::Future>(test: F) -> String {
    let task = chyabrung::futures_util::FutureExt::catch_unwind(AssertUnwindSafe(test));
    let Err(why) = task.await else {
        panic!("this should have failed")
    };
    why.downcast_ref::<String>()
        .cloned()
        .unwrap_or_else(|| why.downcast_ref::<&str>().unwrap().to_string())
}

async fn notes(db: &Db) -> i64 {
    db.table("notes").count().await.unwrap()
}

#[chyabrung::test]
async fn every_test_has_its_own_database() {
    let (one, two) = (
        test_db_with(&migrator()).await,
        test_db_with(&migrator()).await,
    );
    one.table("notes")
        .insert(&json!({ "title": "Milk" }))
        .await
        .unwrap();
    assert_eq!((notes(&one).await, notes(&two).await), (1, 0));
    assert!(
        test_db().await.table("notes").count().await.is_err(),
        "test_db has no tables"
    );
}

#[test]
fn databases_on_a_server_are_deleted_after_the_test() {
    #[derive(Deserialize)]
    struct Name {
        name: String,
    }
    let run = |fut| {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(fut)
    };
    for var in ["CHY_TEST_POSTGRES_URL", "CHY_TEST_MYSQL_URL"] {
        let Ok(url) = std::env::var(var) else {
            eprintln!("skipped: set {var}");
            continue;
        };
        let postgres = var.contains("POSTGRES");
        let made = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        for fails in [false, true] {
            let (url, made) = (url.clone(), made.clone());
            let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
                run(Box::pin(as_a_test(async move {
                    for _ in 0..2 {
                        let db = test_db_on(&url).await;
                        migrator().run(&db).await.unwrap();
                        db.table("notes")
                            .insert(&json!({ "title": "Milk" }))
                            .await
                            .unwrap();
                        assert_eq!(notes(&db).await, 1);
                        let sql = if postgres {
                            "SELECT current_database()::text AS name"
                        } else {
                            "SELECT database() AS name"
                        };
                        let name: Name = db
                            .select_one(sql, Vec::<Value>::new())
                            .await
                            .unwrap()
                            .unwrap();
                        assert!(name.name.starts_with("chy_test_"), "{}", name.name);
                        made.lock().unwrap().push(name.name);
                    }
                    assert!(!fails);
                }))
                    as std::pin::Pin<Box<dyn std::future::Future<Output = ()>>>)
            }));
            assert_eq!(result.is_err(), fails);
        }
        let made = made.lock().unwrap().clone();
        assert_eq!(made.len(), 4);
        run(Box::pin(async move {
            let db = Db::connect(&url).await.unwrap();
            let sql = if postgres {
                "SELECT datname::text AS name FROM pg_database"
            } else {
                "SELECT CAST(schema_name AS CHAR) AS name FROM information_schema.schemata"
            };
            let left: Vec<Name> = db.select(sql, Vec::<Value>::new()).await.unwrap();
            assert!(!left.iter().any(|n| made.contains(&n.name)), "deleted");
        }));
    }
}

/// What `#[chyabrung::test]` does.
async fn as_a_test<F: std::future::Future>(fut: F) -> F::Output {
    chyabrung::test_run::scope(fut).await
}

#[chyabrung::test]
async fn snapshots() {
    let c = TestClient::new(app());
    c.get("/note")
        .send()
        .await
        .hide("id")
        .assert_snapshot("note");
    c.get("/broken").send().await.assert_snapshot("broken");
    assert_snapshot("text", "One\nTwo");
    let why = failure(async { assert_snapshot("text", "One\nThree") }).await;
    assert!(
        why.contains("- Two\n+ Three") && why.contains("--update-snapshots"),
        "{why}"
    );
}

#[chyabrung::test(flavor = "multi_thread")]
async fn load_tests() {
    let c = TestClient::new(app());
    let report = c.get("/note").load().users(8).requests(200).run().await;
    println!("{report}");
    assert_eq!((report.requests(), report.errors()), (200, 0));
    report
        .assert_no_errors()
        .assert_p95(5.seconds())
        .assert_per_second(1);

    let report = c
        .get("/note")
        .load()
        .users(2)
        .during(100.milliseconds())
        .run()
        .await;
    assert!(report.requests() > 2 && report.took >= 100.milliseconds());
    let why = failure(async { report.assert_p95(Duration::ZERO) }).await;
    assert!(
        why.contains("95% of the requests should take at most"),
        "{why}"
    );

    let report = c.get("/broken").load().requests(20).run().await;
    assert_eq!(report.statuses[&404], 20);
    let why = failure(async { report.assert_no_errors() }).await;
    assert!(
        why.contains("20 of 20 requests failed") && why.contains("No such thing"),
        "{why}"
    );
}

#[chyabrung::test]
async fn web_sockets() {
    let c = TestClient::new(app());
    c.get("/login").send().await.assert_ok();
    let mut socket = c.socket("/chat").await;
    let hello: HashMap<String, String> = socket.receive_json().await;
    assert_eq!(hello["cookies"], "who=ann");
    socket.send("one").await;
    socket.send_json(&json!({ "two": 2 })).await;
    socket.assert_see("{\"two\":2}").await;
    socket.send("three").await;
    assert_eq!(socket.receive().await.as_deref(), Some("echo: three"));
    socket.send("bye").await;
    socket.assert_closed().await;

    let why = failure(c.socket("/broken")).await;
    assert!(
        why.contains("/broken did not open a WebSocket: 404"),
        "{why}"
    );
}

fn no_browser() -> bool {
    let places = [
        "/usr/bin/google-chrome",
        "/usr/bin/chromium",
        "/Applications/Google Chrome.app",
    ];
    let windows = [
        "Program Files/Google/Chrome",
        "Program Files (x86)/Microsoft/Edge",
    ]
    .map(|p| format!("C:/{p}"));
    let found = std::env::var_os("CHROME_PATH").is_some()
        || places.iter().any(|p| std::path::Path::new(p).exists())
        || windows.iter().any(|p| std::path::Path::new(p).exists());
    if !found {
        eprintln!("skipped: no Chrome or Edge");
    }
    !found
}

#[chyabrung::test]
async fn a_form_in_a_browser() {
    if no_browser() {
        return;
    }
    let page = TestClient::new(app()).visit("/form").await;
    page.assert_see("New note")
        .await
        .assert_dont_see("Here now")
        .await
        .assert_accessible()
        .await;
    page.assert_value("Title", "old").await;
    page.fill("Title", "Café ☕")
        .await
        .assert_value("title", "Café ☕")
        .await;
    page.fill("Day", "2026-05-01").await;
    page.select("Colour", "Blue")
        .await
        .select("size", "Large")
        .await;
    page.check("I agree").await.uncheck("news").await;
    page.check("agree").await;
    page.attach("Photo", TestFile::image("me.png")).await;
    page.click("Show").await.assert_see("Here now").await;
    page.click("Ask").await.assert_see("Confirmed").await;
    page.resize(390, 844).await;
    assert_eq!(page.run::<u32>("innerWidth").await, 390);
    page.click("Save").await;
    page.assert_see("title=Café ☕ day=2026-05-01 colour=b size=l agree=on photo=me.png:")
        .await;
    page.assert_no_errors().await;

    page.visit("/form")
        .await
        .fill("Title", "Keys")
        .await
        .press("End")
        .await
        .press("!")
        .await
        .press("Enter")
        .await;
    page.assert_see("title=Keys!")
        .await
        .assert_path("/form")
        .await;
}

#[chyabrung::test]
async fn the_browser_shares_cookies_and_the_clock() {
    if no_browser() {
        return;
    }
    let c = TestClient::new(app());
    c.get("/login").send().await.assert_ok();
    let year = now().plus(400.days()).format("%Y").to_string();
    travel(400.days());
    let page = c.visit("/who").await;
    page.assert_see("who=ann").await;
    page.visit("/year").await.assert_see(&year).await;
}

#[chyabrung::test]
async fn failures_in_a_browser_say_what_is_wrong() {
    if no_browser() {
        return;
    }
    let page = TestClient::new(app()).visit("/bad").await;
    let why = failure(page.assert_no_errors()).await;
    assert!(
        why.contains("Oh no 7") && why.contains("missing is not defined"),
        "{why}"
    );
    let why = failure(page.assert_accessible()).await;
    for part in [
        "<html lang",
        "<title>",
        "without alt",
        "without a label",
        "without a name",
        "used twice",
    ] {
        assert!(why.contains(part), "{part}: {why}");
    }
    let why = failure(page.click("Behind")).await;
    assert!(
        why.contains("testing.rs:") && why.contains("is covered by <div"),
        "{why}"
    );
    let picture = why.split("A picture of the page: ").nth(1).unwrap();
    assert!(std::fs::read(picture).unwrap().starts_with(b"\x89PNG"));
    std::fs::remove_file(picture).unwrap();
}

/// The examples of `docs/testing-*.md`.
mod guides {
    use super::*;
    use chyabrung_testing::travel_to;

    #[model]
    pub struct Note {
        pub id: i64,
        pub title: String,
    }

    impl Factory for Note {
        fn definition(fake: &mut Faker) -> Self {
            Note {
                id: 0,
                title: fake.name(),
            }
        }
    }

    #[derive(Serialize, Deserialize)]
    struct Remind {
        to: String,
    }

    #[async_trait]
    impl Job for Remind {
        const NAME: &'static str = "remind";
        async fn handle(&self, ctx: &JobContext) -> Result<()> {
            let mailer: Mailer = ctx.state()?;
            mailer
                .to(&self.to)
                .send(MailMessage::new("Hello").text("Hi"))
                .await
        }
    }

    #[derive(Deserialize, Validate)]
    struct Order {
        #[validate(required)]
        order: i64,
    }

    fn messages(messages: &mut Messages) {
        messages.answer("orders.total", |input: Order| async move {
            Json(input.order + 5)
        });
    }

    async fn pay() -> Result<&'static str> {
        let _: i64 = service::ask("orders.total", json!({ "order": 7 })).await?;
        service::emit("orders.paid", json!({ "order": 7 })).await?;
        Ok("paid")
    }

    fn orders() -> App {
        app()
            .service(Service::new("orders", messages))
            .routes(|route| {
                route.post("/pay", pay);
                route.delete("/private", |_: Auth| async { "ok" });
            })
    }

    #[chyabrung::test]
    async fn databases() {
        let db = test_db_with(&migrator()).await;
        let note = Note::factory().create(&db).await.unwrap().remove(0);
        assert_eq!(Note::on(&db).count().await.unwrap(), 1);
        note.delete_on(&db).await.unwrap();
        assert_eq!(Note::on(&db).count().await.unwrap(), 0);
    }

    #[chyabrung::test]
    async fn jobs_and_mail() {
        let mailer = Mailer::memory("App <app@test>");
        let queue = Queue::memory();
        queue
            .dispatch(Remind {
                to: "ann@example.com".into(),
            })
            .await
            .unwrap();
        let worker = Worker::new(queue)
            .register::<Remind>()
            .state(mailer.clone());
        assert_eq!(worker.drain().await.unwrap(), 1);
        assert_eq!(mailer.sent()[0].to, ["ann@example.com"]);
    }

    #[chyabrung::test]
    async fn services_and_messages() {
        let sent = service::fake().with("orders.total", 12);
        let c = TestClient::new(orders());
        c.post("/pay").send().await.assert_ok();
        sent.assert_asked("orders.total");
        sent.assert_emitted_with("orders.paid", |data| data["order"] == 7);

        c.message("orders.total")
            .json(&json!({ "order": 7 }))
            .send()
            .await
            .assert_ok()
            .assert_json(json!(12));
        c.message("orders.total")
            .json(&json!({}))
            .send()
            .await
            .assert_invalid("order");
        c.delete("/private").send().await.assert_unauthorized();
        c.get("/form").send().await.assert_max_queries(3);
    }

    #[chyabrung::test]
    async fn a_real_server() {
        travel_to("2030-01-01T00:00:00Z".parse::<Timestamp>().unwrap());
        let server = TestClient::new(app()).serve().await;
        let answer = client::get(server.url("/year")).await.unwrap();
        assert!(answer.successful());
        assert_eq!(answer.text(), "2030");
    }
}
