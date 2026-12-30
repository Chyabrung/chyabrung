use chyabrung::prelude::*;
use chyabrung::str::{self, Ulid, Uuid};
use chyabrung::time::Weekday;
use chyabrung_testing::{freeze_second, test_db, travel, travel_back, travel_to, TestClient};
use std::sync::atomic::{AtomicU32, Ordering};

#[model]
pub struct Booking {
    pub id: i64,
    pub starts_on: Date,
    pub ends_on: Option<Date>,
    pub paid_at: Option<Timestamp>,
    pub code: Uuid,
    pub ticket: Ulid,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

async fn bookings() -> Db {
    let db = test_db().await;
    let mut schema = Schema::new(db.dialect());
    schema.create("bookings", |table| {
        table.id();
        table.date("starts_on");
        table.date("ends_on").nullable();
        table.timestamp("paid_at").nullable();
        table.uuid("code");
        table.string("ticket");
        table.timestamps();
    });
    for sql in schema.into_statements() {
        db.execute(&sql, Vec::<Value>::new()).await.unwrap();
    }
    db
}

#[chyabrung::test]
async fn models_keep_dates_and_follow_the_clock() {
    let db = bookings().await;
    travel_to("2026-01-31T10:00:00Z".parse::<Timestamp>().unwrap());
    let (code, ticket) = (str::uuid7(), str::ulid());
    let b = Booking::on(&db)
        .create(&json!({ "starts_on": today(), "ends_on": today().plus(1.month()), "paid_at": now(), "code": code, "ticket": ticket }))
        .await
        .unwrap();
    assert_eq!((b.starts_on, b.ends_on), (civil::date(2026, 1, 31), Some(civil::date(2026, 2, 28))));
    assert_eq!((b.paid_at, b.created_at), (Some(now().timestamp()), Some(now().timestamp())));
    assert_eq!((b.code, b.ticket), (code, ticket));
    travel(3.days());
    let q = || Booking::on(&db);
    assert_eq!(q().where_("code", code).count().await.unwrap(), 1);
    assert_eq!(q().where_("ticket", ticket).count().await.unwrap(), 1);
    assert_eq!(q().where_op("created_at", ">", now().minus(7.days())).count().await.unwrap(), 1);
    assert_eq!(q().where_op("created_at", ">", now().minus(1.day())).count().await.unwrap(), 0);
    assert_eq!(q().where_op("starts_on", "<", today()).count().await.unwrap(), 1);
    assert_eq!(b.created_at.unwrap().for_humans(), "3 days ago");
    assert_eq!(json!(b)["starts_on"], "2026-01-31");
}

#[derive(Debug, Deserialize, Validate)]
struct Trip {
    #[validate(required, today_or_after, label = "arrival date")]
    starts_on: Date,
    #[validate(after_or_equal(starts_on), label = "departure date")]
    ends_on: Option<Date>,
    #[validate(before(starts_on))]
    book_before: Option<Timestamp>,
    #[validate(date_format("%d/%m/%Y"), before_today)]
    birthday: Option<String>,
    #[validate(date)]
    day: Option<String>,
    #[validate(datetime)]
    moment: Option<String>,
    #[validate(timezone)]
    timezone: Option<String>,
}

#[chyabrung::test]
async fn date_rules() {
    travel_to("2026-10-05T12:00:00Z".parse::<Timestamp>().unwrap());
    let app = App::bare().routes(|route| {
        route.post("/", |t: Trip| async move { (t.starts_on.weekday() == Weekday::Monday).to_string() });
    });
    let c = TestClient::new(app);
    let base = json!({ "starts_on": "2026-10-05" });
    let with = |k: &str, v: &str| {
        let mut b = base.clone();
        b[k] = v.into();
        b
    };
    for (field, good, bad, message) in [
        ("starts_on", "2026-10-05", "2026-10-04", "The arrival date field must be today or a later date."),
        ("ends_on", "2026-10-05", "2026-10-04", "The departure date field must be a date after or equal to arrival date."),
        ("book_before", "2026-10-05T01:00:00+02:00", "2026-10-05T01:00:00Z", "The book before field must be a date before arrival date."),
        ("birthday", "04/10/2026", "05/10/2026", "The birthday field must be a date before today."),
        ("birthday", "", "2020-10-05", "The birthday field must match the format %d/%m/%Y."),
        ("birthday", "01/02/2020", "1/2/2020", "The birthday field must match the format %d/%m/%Y."),
        ("day", "2024-02-29", "2023-02-29", "The day field must be a valid date."),
        ("moment", "2024-02-29T09:30:00Z", "2024-02-29T09:30:00", "The moment field must be a valid date and time."),
        ("timezone", "Asia/Kathmandu", "Asia/Nowhere", "The timezone field must be a valid timezone."),
    ] {
        c.post("/").json(&with(field, good)).send().await.assert_ok();
        c.post("/").json(&with(field, bad)).send().await.assert_status(422).assert_see(message);
    }
    c.post("/").json(&with("starts_on", "soon")).send().await.assert_status(422).assert_see("`soon` is not a date (expected e.g. 2026-10-05)");
}

#[chyabrung::test]
async fn dates_in_views() {
    travel_to("2026-10-05T19:30:00Z".parse::<Timestamp>().unwrap());
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("t.chy.rs"),
        r#"{{ t|date }} | {{ t|date("%H:%M") }} | {{ t|date(tz="Asia/Kathmandu") }} | {{ t|date("%H:%M", tz="Asia/Kathmandu") }} | {{ chicago|date("%H:%M") }} | {{ day|date("%-d %B", tz="Asia/Kathmandu") }} | {{ t|for_humans }} | {{ t|compact_for_humans }} | {{ day|for_humans }} | [{{ none|date }}{{ none|for_humans }}]"#,
    )
    .unwrap();
    std::fs::write(dir.path().join("bad.chy.rs"), r#"{{ t|date("%H", tz="Mars") }}"#).unwrap();
    let app = App::bare().views(Views::new(dir.path())).routes(|route| {
        route.get("/", || async {
            let t = now().minus(2.hours());
            view("t", data! { t, chicago: t.in_tz("America/Chicago").unwrap(), day: today().plus(1.day()), none: None::<Timestamp> })
        });
        route.get("/bad", || async { view("bad", data! { t: now() }) });
    });
    let c = TestClient::new(app);
    c.get("/").html().send().await.assert_ok().assert_see(
        "05 Oct 2026 | 17:30 | 05 Oct 2026 | 23:15 | 12:30 | 6 October | 2 hours ago | 2h ago | tomorrow | []",
    );
    c.get("/bad").html().send().await.assert_status(500);
}

static RUNS: AtomicU32 = AtomicU32::new(0);

#[derive(Serialize, Deserialize)]
struct Remind;

#[async_trait]
impl Job for Remind {
    const NAME: &'static str = "remind";
    async fn handle(&self, _: &JobContext) -> Result<()> {
        RUNS.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[chyabrung::test]
async fn jobs_and_cache_until_a_moment() {
    travel_to("2026-10-05T19:30:00Z".parse::<Timestamp>().unwrap());
    let queue = Queue::memory();
    queue.dispatch_later(Remind, 1.month()).await.unwrap();
    queue.dispatch_later(Remind, now().end_of_day().unwrap()).await.unwrap();
    let worker = Worker::new(queue).register::<Remind>();
    Cache::put("today", 1, now().end_of_day().unwrap()).await.unwrap();
    travel(4.hours());
    worker.drain().await.unwrap();
    assert!(RUNS.load(Ordering::SeqCst) == 0 && Cache::has("today").await.unwrap());
    travel(1.hour());
    worker.drain().await.unwrap();
    assert!(RUNS.load(Ordering::SeqCst) == 1 && Cache::missing("today").await.unwrap());
    travel(1.month());
    worker.drain().await.unwrap();
    assert_eq!(RUNS.load(Ordering::SeqCst), 2);
}

#[chyabrung::test]
async fn logins_and_tokens_run_out() {
    let app = App::bare().middleware(sessions(Key::generate())).routes(|route| {
        route.get("/login", |s: Session| async move { s.login(&Identity::new("1")).map(|_| "ok") });
        route.get("/me", |s: Session| async move { s.identity().is_some().to_string() });
    });
    let c = TestClient::new(app);
    c.get("/login").send().await;
    travel(6.days());
    c.get("/me").send().await.assert_see("true");
    travel(8.days());
    c.get("/me").send().await.assert_see("false");

    let jwt = Jwt::with_key(Key::generate());
    let token = jwt.issue_identity(&Identity::new("1")).unwrap();
    travel(2.hours());
    assert!(jwt.verify::<serde_json::Value>(&token).is_err());
}

#[chyabrung::test]
async fn the_clock_stops_and_returns() {
    freeze_second();
    let saved: Timestamp = now().to_string().parse().unwrap();
    assert_eq!(saved, now());
    travel(1.year());
    assert_eq!(saved.diff_in_years(now()), 1);
    travel_back();
    assert_eq!(saved.for_humans(), "just now");
}

#[chyabrung::test]
async fn ids_as_route_parameters() {
    let app = App::bare().routes(|route| {
        route.get("/u/{id}", |Path(id): Path<Uuid>| async move { id.to_string() });
        route.get("/t/{id}", |Path(id): Path<Ulid>| async move { id.to_string() });
    });
    let c = TestClient::new(app);
    let (uuid, ulid) = (str::uuid(), str::ulid());
    c.get(&format!("/u/{uuid}")).send().await.assert_ok().assert_see(&uuid.to_string());
    c.get(&format!("/t/{ulid}")).send().await.assert_ok().assert_see(&ulid.to_string());
    c.get("/u/7").send().await.assert_status(400);
}
