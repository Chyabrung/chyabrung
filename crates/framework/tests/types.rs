//! Every column type, written and read through a model, on every database.

use chyabrung::prelude::*;
use chyabrung::str::{Ulid, Uuid};
use chyabrung_testing::{test_db_on, TestClient};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Draft,
    InReview,
}

#[model]
#[derive(PartialEq)]
struct Thing {
    id: i64,
    name: String,
    body: String,
    small: i32,
    big: i64,
    ratio: f64,
    price: String,
    active: bool,
    settings: JsonValue,
    tags: Vec<String>,
    at: Timestamp,
    day: Date,
    bs_day: BsDate,
    code: Uuid,
    short_code: Ulid,
    status: Status,
    file: Vec<u8>,
}

#[model(table = "things")]
#[derive(PartialEq)]
struct Maybe {
    id: i64,
    name: Option<String>,
    body: Option<String>,
    small: Option<i32>,
    big: Option<i64>,
    ratio: Option<f64>,
    price: Option<String>,
    active: Option<bool>,
    settings: Option<JsonValue>,
    tags: Option<Vec<String>>,
    at: Option<Timestamp>,
    day: Option<Date>,
    bs_day: Option<BsDate>,
    code: Option<Uuid>,
    short_code: Option<Ulid>,
    status: Option<Status>,
    file: Option<Vec<u8>>,
}

fn thing(n: usize) -> Thing {
    let at = |s: &str| s.parse::<Timestamp>().unwrap();
    Thing {
        id: 0,
        name: ["plain", "", "it's \"ü\" ? \\ 日本 🥁"][n].into(),
        body: ["text", "", "a\nb\tc"][n].repeat([1, 1, 30_000][n]),
        small: [7, i32::MIN, i32::MAX][n],
        big: [7, i64::MIN, i64::MAX][n],
        ratio: [0.1, -1.7e300, 123_456_789.123_456_78][n],
        price: ["19.99", "-0.01", "1234567890.25"][n].into(),
        active: n != 1,
        settings: [json!({ "theme": "dark", "sizes": [1, 2.5, null] }), json!([]), json!({ "text": "it's ü", "deep": { "a": [true] } })][n].clone(),
        tags: [vec!["a".to_string(), "b, c".into()], vec![], vec!["\"".into()]][n].clone(),
        at: at(["2026-05-01T10:00:00Z", "1969-12-31T23:59:59Z", "2099-12-31T23:59:59Z"][n]),
        day: ["2026-05-01", "1900-01-01", "2100-12-31"][n].parse().unwrap(),
        bs_day: ["2083-01-18", "2000-01-01", "2083-02-31"][n].parse().unwrap(),
        code: ["7c9e6679-7425-40de-944b-e07fc1f90ae7", "00000000-0000-0000-0000-000000000000", "ffffffff-ffff-ffff-ffff-ffffffffffff"][n].parse().unwrap(),
        short_code: "01K7XRWX0E4CMFRGZ8F5T0XFJN".parse().unwrap(),
        status: [Status::Draft, Status::InReview, Status::Draft][n],
        file: [vec![1, 2, 3], vec![], (0..=255).collect()][n].clone(),
    }
}

async fn every_type(db: Db) {
    let d = db.dialect();
    let mut schema = Schema::new(d);
    schema.create("things", |t| {
        t.id();
        t.string("name").nullable();
        t.text("body").nullable();
        t.integer("small").nullable();
        t.big_integer("big").nullable();
        t.float("ratio").nullable();
        t.decimal("price", 15, 2).nullable();
        t.boolean("active").nullable();
        t.json("settings").nullable();
        t.json("tags").nullable();
        t.timestamp("at").nullable();
        t.date("day").nullable();
        t.string("bs_day").nullable();
        t.uuid("code").nullable();
        t.string("short_code").nullable();
        t.string("status").nullable();
        t.binary("file").nullable();
    });
    for sql in schema.statements() {
        db.execute(sql, Vec::<Value>::new()).await.unwrap();
    }

    for n in 0..3 {
        let mut made = Thing::on(&db).create(&thing(n)).await.unwrap();
        let expected = Thing { id: made.id, ..thing(n) };
        assert_eq!(made, expected, "{d:?} {n}: create");
        assert_eq!(Thing::on(&db).find(made.id).await.unwrap(), expected, "{d:?} {n}: find");

        // Another row, then back: `save` writes every type too.
        let other = Thing { id: made.id, ..thing((n + 1) % 3) };
        made = other.clone();
        made.save_on(&db).await.unwrap();
        assert_eq!(Thing::on(&db).find(made.id).await.unwrap(), other, "{d:?} {n}: save");
        expected.clone().save_on(&db).await.unwrap();

        // Found by a value of each type that can be compared.
        let id = expected.id;
        let e = &expected;
        for (column, value) in [
            ("name", Value::from(e.name.clone())),
            ("small", e.small.into()),
            ("big", e.big.into()),
            ("ratio", e.ratio.into()),
            ("price", e.price.clone().into()),
            ("active", e.active.into()),
            ("at", e.at.into()),
            ("day", e.day.into()),
            ("bs_day", e.bs_day.into()),
            ("code", e.code.into()),
            ("short_code", e.short_code.into()),
        ] {
            let found = Thing::on(&db).where_("id", id).where_(column, value.clone()).count().await;
            assert_eq!(found.unwrap_or_else(|e| panic!("{d:?} {column}: {}", e.message())), 1, "{d:?} {n}: where {column} = {value:?}");
            let found = Thing::on(&db).where_("id", id).where_in(column, [value.clone()]).count().await;
            assert_eq!(found.unwrap_or_else(|e| panic!("{d:?} {column}: {}", e.message())), 1, "{d:?} {n}: where {column} in {value:?}");
        }
    }

    // In order, not as text: -0.01 < 19.99 < 1234567890.25, and so on.
    for column in ["small", "big", "price", "at", "day", "bs_day"] {
        let ids: Vec<i64> = Thing::on(&db).order_by(column).get().await.unwrap().iter().map(|t| t.id).collect();
        assert_eq!(ids, [2, 1, 3], "{d:?}: order by {column}");
    }

    // Nothing in every column, set at once and one after the other.
    let none = Maybe {
        id: 0, name: None, body: None, small: None, big: None, ratio: None, price: None, active: None, settings: None, tags: None,
        at: None, day: None, bs_day: None, code: None, short_code: None, status: None, file: None,
    };
    let made = Maybe::on(&db).create(&none).await.unwrap();
    assert_eq!(Maybe::on(&db).find(made.id).await.unwrap(), Maybe { id: made.id, ..none.clone() }, "{d:?}: empty");
    let mut full = Maybe::on(&db).find(1).await.unwrap();
    assert_eq!((full.price.as_deref(), full.code, full.file.as_deref()), (Some("19.99"), Some(thing(0).code), Some(&[1, 2, 3][..])), "{d:?}");
    full = Maybe { id: full.id, ..none };
    full.save_on(&db).await.unwrap();
    assert_eq!(Maybe::on(&db).find(1).await.unwrap(), full, "{d:?}: emptied");
}

#[chyabrung::test]
async fn every_type_on_sqlite() {
    every_type(test_db_on("sqlite::memory:").await).await;
}

#[chyabrung::test]
async fn every_type_on_the_servers() {
    for name in ["CHY_TEST_POSTGRES_URL", "CHY_TEST_MYSQL_URL"] {
        if let Ok(url) = std::env::var(name) {
            every_type(test_db_on(&url).await).await;
        }
    }
}

/// The rules `chy make:resource` writes for a `decimal`.
#[derive(Debug, Serialize, Deserialize, Validate)]
struct Priced {
    #[validate(required, max_decimals = 2, max = 13)]
    price: String,
    #[validate(max_decimals = 2, max = 13)]
    #[serde(default)]
    sale: Option<String>,
    code: Uuid,
    #[serde(default)]
    extra: Option<JsonValue>,
}

#[chyabrung::test]
async fn requests_refuse_what_a_column_cannot_hold() {
    let c = TestClient::new(App::bare().routes(|route| {
        route.post("/", |input: Priced| async move { Json(input) });
    }));
    let code = "7c9e6679-7425-40de-944b-e07fc1f90ae7";
    for price in ["0", "19.99", "-5.5", "9999999999.99", "1234567890123"] {
        c.post("/").json(&json!({ "price": price, "code": code, "extra": { "a": 1 } })).send().await.assert_ok().assert_json_path("price", price);
    }
    for price in ["", " ", "abc", "1.999", "1,50", "1e5", "NaN", ".5", "5.", "12345678901234", "19.99 "] {
        c.post("/").json(&json!({ "price": price, "code": code })).send().await.assert_invalid("price");
    }
    c.post("/").json(&json!({ "price": "1", "sale": "x", "code": code })).send().await.assert_invalid("sale");
    c.post("/").json(&json!({ "price": "1", "sale": null, "code": code })).send().await.assert_ok();
    c.post("/").json(&json!({ "price": "1", "code": "not-a-uuid" })).send().await.assert_status(422).assert_see("code");
    c.post("/").form(&json!({ "price": "2.50", "sale": "", "code": code })).send().await.assert_ok().assert_json_path("price", "2.50");
}

#[model(fillable = ["name", "password_hash"])]
struct Secretive {
    id: i64,
    name: String,
    #[serde(skip_serializing, default)]
    password_hash: String,
    #[serde(skip_serializing, default)]
    reset_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    nickname: Option<String>,
}

#[chyabrung::test]
async fn hidden_fields_are_saved() {
    let mut schema = Schema::new(chyabrung::db::Dialect::Sqlite);
    schema.create("secretives", |table| {
        table.id();
        table.string("name");
        table.string("password_hash");
        table.string("reset_code").nullable();
        table.string("nickname").nullable();
    });
    let db = Db::memory().await.unwrap();
    for sql in schema.statements() {
        db.execute_script(sql).await.unwrap();
    }
    db.scope(async {
        let mut ann = Secretive::create(&json!({ "name": "Ann", "password_hash": "one" })).await.unwrap();
        ann.password_hash = "two".into();
        ann.reset_code = Some("123".into());
        ann.nickname = Some("A".into());
        ann.save().await.unwrap();
        assert!(!json!(ann).to_string().contains("two"), "still not in JSON");

        let mut ann = ann.refresh().await.unwrap();
        assert_eq!((ann.password_hash.as_str(), ann.reset_code.as_deref(), ann.nickname.as_deref()), ("two", Some("123"), Some("A")));
        ann.fill(&json!({ "name": "Anna" })).unwrap();
        assert_eq!(ann.password_hash, "two");
        ann.reset_code = None;
        ann.nickname = None;
        ann.save().await.unwrap();
        let ann = ann.refresh().await.unwrap();
        assert_eq!((ann.name.as_str(), ann.password_hash.as_str(), ann.reset_code, ann.nickname), ("Anna", "two", None, None));

        let lost: Secretive = serde_json::from_value(json!({ "id": 1, "name": "Ann" })).unwrap();
        lost.save().await.unwrap();
        assert_eq!(Secretive::find(1).await.unwrap().password_hash, "two", "a blank does not replace it");
    })
    .await;
}

#[chyabrung::test]
async fn a_search_without_an_index_says_what_to_do() {
    let mut dbs = vec![Db::memory().await.unwrap()];
    if let Ok(url) = std::env::var("CHY_TEST_MYSQL_URL") {
        dbs.push(test_db_on(&url).await);
    }
    for db in dbs {
        db.execute("CREATE TABLE pages (id BIGINT PRIMARY KEY, title VARCHAR(255))", Vec::<Value>::new()).await.unwrap();
        let found = db.table("pages").search(&["title"], "drum").get_json().await;
        assert!(found.unwrap_err().message().contains("chy make:search"));
    }
}
