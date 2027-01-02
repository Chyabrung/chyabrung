//! What the ORM writes and reads stays exact: only the columns that changed,
//! every digit, and no row outside a scope. Runs on in-memory SQLite, and on
//! the servers of `CHY_TEST_POSTGRES_URL` / `CHY_TEST_MYSQL_URL` when set (the
//! tables listed in `reset` are dropped and recreated).

use chyabrung::db::{Dialect, LoadRelations, ModelHooks, QueryBuilder};
use chyabrung::prelude::*;
use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};

const NONE: [Value; 0] = [];

#[model(table = "r_books", hooks)]
struct Book {
    id: i64,
    shelf_id: i64,
    title: String,
    slug: String,
    price: Option<String>,
    /// Any JSON, also a plain text or number.
    meta: Option<serde_json::Value>,
    tags: Option<serde_json::Value>,
    created_at: Option<String>,
    updated_at: Option<String>,
    deleted_at: Option<String>,
}

static UPDATING: AtomicUsize = AtomicUsize::new(0);

impl ModelHooks for Book {
    async fn updating(data: &mut serde_json::Value, _db: &Db) -> Result<()> {
        UPDATING.fetch_add(1, Ordering::SeqCst);
        let title = data["title"].as_str().expect("the hook sees every column").to_string();
        data["slug"] = title.to_lowercase().into();
        Ok(())
    }
    async fn created(&self, _db: &Db) -> Result<()> {
        if self.title == "refused" {
            return Err(Error::unprocessable("refused"));
        }
        Ok(())
    }
}

#[model(table = "r_shelves")]
struct Shelf {
    id: i64,
    name: String,
    #[has_many]
    books: Vec<Book>,
    #[has_one(foreign_key = "shelf_id")]
    first: Option<Book>,
    #[belongs_to_many(pivot = "r_shelf_label", related_pivot_key = "label_id")]
    labels: Vec<Label>,
}

#[model(table = "r_labels", hooks)]
struct Label {
    id: i64,
    name: String,
}

impl ModelHooks for Label {
    async fn created(&self, _db: &Db) -> Result<()> {
        if self.name == "refused" {
            return Err(Error::unprocessable("refused"));
        }
        Ok(())
    }
}

/// JSON writes other names than the columns have.
#[model(table = "r_people", fillable = ["first_name", "kind"])]
#[serde(rename_all(serialize = "camelCase"))]
struct Person {
    id: i64,
    first_name: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(skip_serializing, default)]
    secret_code: Option<String>,
    created_at: Option<String>,
    updated_at: Option<String>,
    #[has_many(foreign_key = "person_id")]
    old_pets: Vec<Pet>,
    old_pets_count: Option<i64>,
}

#[model(table = "r_pets")]
struct Pet {
    id: i64,
    person_id: i64,
    #[serde(rename(serialize = "petName"))]
    name: String,
}

/// Its first condition is an `or_where`.
#[model(table = "r_labels", hooks)]
struct RedLabel {
    id: i64,
    name: String,
}

impl ModelHooks for RedLabel {
    fn global_scope(q: QueryBuilder) -> QueryBuilder {
        q.or_where("name", "red")
    }
}

/// The database makes the key.
#[model(table = "r_tickets")]
struct Ticket {
    id: String,
    seat: String,
}

async fn run(db: &Db, sql: &str) {
    db.execute(sql, NONE).await.unwrap_or_else(|e| panic!("{sql}: {e}"));
}

async fn reset(db: &Db) {
    let mut s = Schema::new(db.dialect());
    for table in ["r_books", "r_shelf_label", "r_shelves", "r_labels", "r_pets", "r_people", "r_rows"] {
        s.drop_if_exists(table);
    }
    s.create("r_shelves", |t| {
        t.id();
        t.string("name");
    });
    s.create("r_books", |t| {
        t.id();
        t.foreign_id("shelf_id").index();
        t.string("title");
        t.string("slug").default("");
        t.decimal("price", 30, 10).nullable();
        t.json("meta").nullable();
        t.json("tags").nullable();
        t.timestamps();
        t.soft_deletes();
    });
    s.create("r_labels", |t| {
        t.id();
        t.string("name");
    });
    s.create("r_shelf_label", |t| {
        t.id();
        t.string("name").nullable();
        t.string("added_by").nullable();
        t.foreign_id("shelf_id").references("r_shelves", "id");
        t.foreign_id("label_id").references("r_labels", "id");
        t.unique_on(&["shelf_id", "label_id"]);
    });
    s.create("r_people", |t| {
        t.id();
        t.string("first_name");
        t.string("type");
        t.string("secret_code").nullable();
        t.timestamps();
    });
    s.create("r_pets", |t| {
        t.id();
        t.foreign_id("person_id");
        t.string("name");
    });
    s.create("r_rows", |t| {
        t.id();
        t.big_integer("team_id");
        t.string("name").default("unnamed");
        t.string("note").nullable();
        t.decimal("amount", 30, 10).default(0);
        t.string("sku").nullable().unique();
    });
    for sql in s.statements() {
        run(db, sql).await;
    }
    db.clear_schema_cache();
}

/// The whole number of rows, and their statements, that `f` runs.
async fn queries<T>(f: impl Future<Output = T>) -> (Vec<(String, usize)>, T) {
    let log = chyabrung::debug::QueryLog::default();
    let done = chyabrung::debug::collect_queries(log.clone(), f).await;
    (log.queries().all.iter().map(|q| (q.sql.to_string(), q.rows)).collect(), done)
}

async fn scopes(db: &Db) {
    let rows = |team: i64| db.table("r_rows").scoped_to("team_id", team);
    rows(1).insert(&json!({ "name": "mine", " team_id": 2, "TEAM_ID": 2 })).await.unwrap();
    rows(2).insert(&json!({ "name": "theirs" })).await.unwrap();
    for column in ["team_id", " team_id", "team_id ", "TEAM_ID", "Team_Id", "r_rows.team_id", "r_rows. team_id", "team_\u{130}d"] {
        // Refused by the database, or left out: never another team.
        let _ = rows(1).update(&json!({ column: 2, "note": "changed" })).await;
        let _ = rows(1).insert(&json!({ column: 2, "name": "more" })).await;
        assert!(rows(1).increment(column, 1).await.is_err(), "{column:?}");
        let teams: Vec<i64> = db.table("r_rows").where_("name", "theirs").or_where_op("team_id", ">", 1).pluck("team_id").await.unwrap();
        assert_eq!(teams, [2], "{column:?} moved a row to another team");
    }
    assert_eq!(rows(1).where_("note", "changed").count().await.unwrap(), rows(1).count().await.unwrap() - 1);

    for name in ["red", "blue"] {
        Label::on(db).create(&json!({ "name": name })).await.unwrap();
    }
    assert_eq!(RedLabel::on(db).where_("name", "blue").count().await.unwrap(), 0, "the scope became an OR");
    let always = db.table("r_labels").where_("name", "blue").where_always(|q| q.or_where("name", "red"));
    assert_eq!(always.count().await.unwrap(), 0);

    db.table("r_rows").insert(&json!({ "team_id": 3, "note": "x" })).await.unwrap();
    let q = || db.table("r_rows").where_("team_id", 3);
    assert_eq!(q().where_not_in("note", vec![Some("y"), None]).count().await.unwrap(), 1);
    assert_eq!(q().where_not_in("note", vec![Some("x"), None]).count().await.unwrap(), 0);
    assert_eq!(q().where_not_in("note", vec![None::<&str>]).count().await.unwrap(), 1);
    assert_eq!(q().where_not_in("note", Vec::<String>::new()).count().await.unwrap(), 1);
}

async fn inserts(db: &Db) {
    let rows = || db.table("r_rows").where_("team_id", 7).order_by("id");
    let all = [json!({ "team_id": 7 }), json!({ "team_id": 7, "name": "a", "sku": "s1" }), json!({ "team_id": 7, "note": "n" }), json!({ "team_id": 7, "name": "b" })];
    assert_eq!(db.table("r_rows").insert_many(&all).await.unwrap(), 4);
    assert_eq!(rows().pluck::<String>("name").await.unwrap(), ["unnamed", "a", "unnamed", "b"]);
    let again = [json!({ "team_id": 7, "sku": "s1" }), json!({ "team_id": 7, "sku": "s2", "name": "c" })];
    assert_eq!(db.table("r_rows").insert_or_ignore(&again).await.unwrap(), 1);
    db.table("r_rows").upsert(&[json!({ "team_id": 7, "sku": "s1", "note": "up" }), json!({ "team_id": 7, "sku": "s3", "note": "up", "name": "d" })], &["sku"], &["note"]).await.unwrap();
    assert_eq!(rows().pluck::<String>("name").await.unwrap(), ["unnamed", "a", "unnamed", "b", "c", "d"]);
    // One bad row: none is kept, also when SQLite needs several statements.
    assert!(db.table("r_rows").insert_many(&[json!({ "team_id": 7 }), json!({ "team_id": 7, "name": "e", "sku": "s1" })]).await.is_err());
    assert_eq!(rows().count().await.unwrap(), 6);
}

async fn digits(db: &Db) {
    let rows = || db.table("r_rows").where_("team_id", 8);
    let amount = || async { rows().select(&["amount"]).first::<String>().await.unwrap().unwrap().trim_end_matches('0').to_string() };
    db.table("r_rows").insert(&json!({ "team_id": 8, "amount": "12345678901234567.89" })).await.unwrap();
    if db.dialect() == Dialect::Sqlite {
        return;
    }
    rows().increment("amount", 0.01).await.unwrap();
    assert_eq!(amount().await, "12345678901234567.9", "{:?}", db.dialect());
    rows().decrement("amount", 0.1).await.unwrap();
    assert_eq!(amount().await, "12345678901234567.8");
    rows().update(&json!({ "amount": 1234567890.1234567 })).await.unwrap();
    assert_eq!(amount().await, "1234567890.1234567");
    assert_eq!(rows().where_("amount", 1234567890.1234567).count().await.unwrap(), 1);
    db.table("r_rows").where_("team_id", 8).increment("id", 0).await.unwrap();
}

async fn saving(db: &Db) {
    let shelf = Shelf::on(db).create(&json!({ "name": "s" })).await.unwrap().id;
    let new = json!({ "shelf_id": shelf, "title": "Old", "price": "1.5", "id": 900 });
    let mut book = Book::on(db).create(&new).await.unwrap();
    assert_ne!(book.id, 900, "a visitor chose the id");
    assert_eq!(Book::on(db).force_create(&new).await.unwrap().id, 900);

    // Another request changes the price and deletes the book meanwhile.
    Book::on(db).where_("id", book.id).update(&json!({ "price": "9.5", "updated_at": "2001-01-01T00:00:00Z" })).await.unwrap();
    Book::on(db).find(book.id).await.unwrap().delete_on(db).await.unwrap();
    let id = book.id;
    let now_ = || async { Book::on(db).with_trashed().find(id).await.unwrap() };
    let price = |b: &Book| b.price.as_deref().unwrap().trim_end_matches('0').to_string();
    let hooks = UPDATING.load(Ordering::SeqCst);
    let (sent, done) = queries(book.clone().edit_on(db, |_| Ok(()))).await;
    done.unwrap();
    assert!(sent.is_empty() && UPDATING.load(Ordering::SeqCst) == hooks, "nothing changed, yet {sent:?}");
    book.edit_on(db, |b| b.fill(&json!({ "title": "New" }))).await.unwrap();
    let saved = now_().await;
    assert_eq!((saved.title.as_str(), saved.slug.as_str(), price(&saved).as_str()), ("New", "new", "9.5"));
    assert!(saved.deleted_at.is_some() && !saved.updated_at.as_deref().unwrap().starts_with("2001"));
    assert_eq!(UPDATING.load(Ordering::SeqCst), hooks + 1);

    let refused = book.clone().edit_on(db, |b| {
        b.title = "Half".into();
        Err(Error::unprocessable("no"))
    }).await;
    assert_eq!(refused.unwrap_err().status().as_u16(), 422);
    assert_eq!(now_().await.title, "New");
    assert!(book.clone().edit_on(db, |b| { b.id += 1; Ok(()) }).await.is_err());

    // `save` writes every column, and leaves the book deleted.
    book.save_on(db).await.unwrap();
    assert!(price(&now_().await) == "1.5" && now_().await.deleted_at.is_some(), "`save` brought the row back");
    book.restore_on(db).await.unwrap();
    assert!(now_().await.deleted_at.is_none());

    // A bulk update counts as a change too.
    let old = "2001-01-01T00:00:00Z";
    Book::on(db).where_("id", book.id).update(&json!({ "updated_at": old })).await.unwrap();
    assert!(now_().await.updated_at.unwrap().starts_with("2001"));
    Book::on(db).where_("id", book.id).update(&json!({ "title": "Bulk" })).await.unwrap();
    assert!(!now_().await.updated_at.unwrap().starts_with("2001"));

    let gone = now_().await;
    gone.force_delete_on(db).await.unwrap();
    assert_eq!(gone.clone().edit_on(db, |b| { b.title = "x".into(); Ok(()) }).await.unwrap_err().status().as_u16(), 404);

    // The hook refused the row: it must not stay.
    let before = Book::on(db).count().await.unwrap();
    let e = Book::on(db).create(&json!({ "shelf_id": shelf, "title": "refused" })).await.unwrap_err();
    assert_eq!(e.status().as_u16(), 422);
    assert_eq!(Book::on(db).count().await.unwrap(), before);
}

async fn json_values(db: &Db) {
    let shelf = Shelf::on(db).create(&json!({ "name": "json" })).await.unwrap();
    for meta in [json!("hello"), json!("5"), json!("[]"), json!("it's \\ \"q\""), json!(5), json!(1.5), json!(true), json!([]), json!([1, "a", null]), json!({ "a": [{}] }), json!(null)] {
        let mut book = Book::on(db).create(&json!({ "shelf_id": shelf.id, "title": "J", "meta": meta })).await.unwrap();
        let want = (!meta.is_null()).then(|| meta.clone());
        assert_eq!(book.meta, want, "{:?} created", db.dialect());
        book.edit_on(db, |b| { b.tags = b.meta.take(); Ok(()) }).await.unwrap();
        let saved = Book::on(db).find(book.id).await.unwrap();
        assert_eq!((&saved.meta, &saved.tags), (&None, &want), "{:?} saved", db.dialect());
        // Through a relation, and a relation inside what is loaded already.
        let mut shelves = [Shelf::on(db).with(&["books"]).find(shelf.id).await.unwrap()];
        shelves.load_missing_on(db, &["books", "labels"]).await.unwrap();
        assert_eq!(shelves[0].books[0].tags, want);
        saved.force_delete_on(db).await.unwrap();
    }
    // A text a visitor typed is no list.
    for title in ["[]", "{}", "[1, 2]", "{\"a\":1}", "null", "5"] {
        db.table("r_labels").insert(&json!({ "name": title })).await.unwrap();
        let q = || db.table("r_labels").order_by_desc("id").limit(1);
        let row: serde_json::Value = q().first().await.unwrap().unwrap();
        assert_eq!(row["name"], title);
        assert_eq!(q().get_json().await.unwrap()[0]["name"], title);
    }
    // The fields of a struct read JSON on every database.
    #[derive(Deserialize, Serialize, Debug, PartialEq)]
    struct Size {
        w: i64,
    }
    #[derive(Deserialize)]
    struct Row {
        meta: Size,
        tags: Vec<String>,
    }
    db.table("r_books").insert(&json!({ "shelf_id": shelf.id, "title": "typed", "meta": { "w": 3 }, "tags": ["a", "b"] })).await.unwrap();
    let row: Row = db.table("r_books").where_("title", "typed").first_or_fail().await.unwrap();
    assert_eq!((row.meta, row.tags), (Size { w: 3 }, vec!["a".to_string(), "b".to_string()]));
}

async fn names(db: &Db) {
    let mut ann = Person::on(db).create(&json!({ "first_name": "Ann", "type": "admin" })).await.unwrap();
    assert!(ann.created_at.is_some());
    db.table("r_people").where_("id", ann.id).update(&json!({ "secret_code": "s" })).await.unwrap();
    ann = Person::on(db).find(ann.id).await.unwrap();
    ann.first_name = "Anna".into();
    ann.kind = "guest".into();
    ann.save_on(db).await.unwrap();
    let saved = Person::on(db).find(ann.id).await.unwrap();
    assert_eq!((saved.first_name.as_str(), saved.kind.as_str(), saved.secret_code.as_deref()), ("Anna", "guest", Some("s")));
    ann.fill(&json!({ "first_name": "Bea", "id": 5 })).unwrap();
    assert_eq!((ann.first_name.as_str(), ann.kind.as_str()), ("Bea", "guest"));
    Pet::on(db).create(&json!({ "person_id": ann.id, "name": "Rex" })).await.unwrap();
    let mut ann = Person::on(db).with(&["old_pets"]).with_count(&["old_pets"]).find(ann.id).await.unwrap();
    assert_eq!((ann.old_pets.len(), ann.old_pets_count), (1, Some(1)), "the relation was not filled");
    ann.load_missing_on(db, &["old_pets"]).await.unwrap();
    assert_eq!(ann.old_pets[0].name, "Rex");
    let shown = serde_json::to_value(&ann).unwrap();
    assert_eq!((&shown["firstName"], &shown["type"], &shown["oldPets"][0]["petName"]), (&json!("Anna"), &json!("guest"), &json!("Rex")));
}

async fn relations(db: &Db) {
    let shelf = Shelf::on(db).create(&json!({ "name": "labels" })).await.unwrap();
    let other = Shelf::on(db).create(&json!({ "name": "other" })).await.unwrap();
    db.scope(async {
        let label = shelf.labels().create(&json!({ "name": "new" })).await.unwrap();
        assert_eq!(shelf.labels().get().await.unwrap().iter().map(|l| l.id).collect::<Vec<_>>(), [label.id], "created, but not linked");
        shelf.labels().force_create(&json!({ "name": "forced" })).await.unwrap();
        let labels = Label::query().count().await.unwrap();
        assert!(shelf.labels().create(&json!({ "name": "refused" })).await.is_err());
        assert_eq!((Label::query().count().await.unwrap(), shelf.labels().count().await.unwrap()), (labels, 2));

        // The pivot table has an `id` and a `name` too: plain names are those of the label.
        assert_eq!(shelf.labels().where_("id", label.id).or_where("name", "forced").order_by("name").get().await.unwrap().len(), 2);
        assert_eq!(shelf.labels().find(label.id).await.unwrap().name, "new");
        assert_eq!(shelf.labels().where_in("id", [label.id]).order_by_desc("id").first().await.unwrap().unwrap().id, label.id);
        assert_eq!(shelf.labels().where_null("added_by").count().await.unwrap(), 2, "a column of the pivot table");
        assert_eq!(Shelf::query().where_has("labels", |q| q.where_("id", label.id).where_("name", "new").where_null("added_by")).count().await.unwrap(), 1);
        assert_eq!(Shelf::query().doesnt_have("labels").count().await.unwrap(), Shelf::query().count().await.unwrap() - 1);

        let mut ids = Vec::new();
        for n in 0..30 {
            ids.push(Label::create(&json!({ "name": format!("l{n}") })).await.unwrap().id);
        }
        let linked = || async {
            let mut all: Vec<i64> = shelf.labels().get().await.unwrap().iter().map(|l| l.id).collect();
            all.sort();
            all
        };
        let (sent, done) = queries(shelf.labels().sync(ids.iter().chain(&ids).copied())).await;
        done.unwrap();
        assert!(sent.len() <= 3, "{} queries for a sync", sent.len());
        assert_eq!(linked().await, ids);
        other.labels().sync([ids[0]]).await.unwrap();
        shelf.labels().sync(ids[5..10].iter().map(|id| id.to_string())).await.unwrap();
        assert_eq!(linked().await, ids[5..10]);
        assert!(shelf.labels().sync([ids[1], 999_999]).await.is_err(), "a label that does not exist");
        assert_eq!(linked().await, ids[5..10], "a failed sync changed something");
        shelf.labels().sync(Vec::<i64>::new()).await.unwrap();
        assert!(linked().await.is_empty());
        assert_eq!(other.labels().count().await.unwrap(), 1);

        let books: Vec<_> = (0..200).map(|n| json!({ "shelf_id": if n % 2 == 0 { shelf.id } else { other.id }, "title": format!("b{n}") })).collect();
        db.table("r_books").insert_many(&books).await.unwrap();
        for (find, most) in [(vec![shelf.id, other.id], 4), (vec![shelf.id], 2)] {
            let (sent, shelves) = queries(Shelf::with(&["first"]).where_in("id", find).order_by("id").get()).await;
            let shelves = shelves.unwrap();
            assert_eq!(shelves[0].first.as_ref().unwrap().title, "b0");
            assert!(shelves.get(1).is_none_or(|s| s.first.as_ref().unwrap().title == "b1"));
            assert!(sent.iter().map(|(_, rows)| rows).sum::<usize>() <= most, "{sent:?}");
        }
    })
    .await;
}

async fn all(db: Db) {
    // The hooks count for all databases together, so one at a time.
    static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _turn = TURN.lock().await;
    reset(&db).await;
    scopes(&db).await;
    inserts(&db).await;
    digits(&db).await;
    saving(&db).await;
    json_values(&db).await;
    names(&db).await;
    relations(&db).await;
}

#[tokio::test]
async fn on_sqlite() {
    let db = Db::memory().await.unwrap();
    all(db.clone()).await;
    // A statement that fails undoes only itself here.
    let rows = || db.table("r_rows").where_("team_id", 60);
    db.transaction(|tx| async move {
        tx.table("r_rows").insert(&json!({ "team_id": 60 })).await?;
        assert!(tx.table("nowhere").count().await.is_err());
        Ok(())
    })
    .await
    .unwrap();
    assert_eq!(rows().count().await.unwrap(), 1);
}

async fn postgres_types(db: &Db) {
    for (sql, want) in [
        ("INTERVAL '1 year 2 mons -3 days -04:05:06.5'", json!("1 year 2 mons -3 days -04:05:06.500")),
        ("INTERVAL '0'", json!("00:00:00")),
        ("'10.0.0.1'::inet", json!("10.0.0.1")),
        ("'2001:db8::1/64'::inet", json!("2001:db8::1/64")),
        ("'10.0.0.0/8'::cidr", json!("10.0.0.0/8")),
        ("'10.0.0.1/32'::cidr", json!("10.0.0.1/32")),
        ("'08:00:2b:01:02:03'::macaddr", json!("08:00:2b:01:02:03")),
        ("'08:30:00.5-05:45'::timetz", json!("08:30:00.500-05:45")),
        ("'08:30:00+02'::timetz", json!("08:30:00+02:00")),
        ("B'1010'", json!("1010")),
        ("'infinity'::timestamptz", json!("infinity")),
        ("'-infinity'::date", json!("-infinity")),
        ("'0044-03-15 BC'::date", json!("0044-03-15 BC")),
        ("'20000-01-02 03:04:05'::timestamp", json!("20000-01-02T03:04:05")),
        ("ARRAY[1.50, NULL]::numeric[]", json!(["1.50", null])),
        ("ARRAY[1, NULL, 3]::int4[]", json!([1, null, 3])),
        ("ARRAY['a', NULL]::text[]", json!(["a", null])),
        ("ARRAY[[1,2],[3,4]]::int8[]", json!([[1, 2], [3, 4]])),
        ("ARRAY[0.1]::float4[]", json!([0.1])),
        ("ARRAY['2026-01-02']::date[]", json!(["2026-01-02"])),
        ("ARRAY['2026-01-02 03:04:05+00']::timestamptz[]", json!(["2026-01-02T03:04:05Z"])),
        ("ARRAY['7c9e6679-7425-40de-944b-e07fc1f90ae7']::uuid[]", json!(["7c9e6679-7425-40de-944b-e07fc1f90ae7"])),
        ("ARRAY['{\"a\":1}', '\"x\"']::jsonb[]", json!([{ "a": 1 }, "x"])),
        ("ARRAY['happy']::r_mood[]", json!(["happy"])),
        ("'{}'::text[]", json!([])),
        ("'[]'::jsonb", json!([])),
        ("'null'::jsonb", json!(null)),
    ] {
        let rows: Vec<serde_json::Value> = db.select(&format!("SELECT {sql} AS v"), NONE).await.unwrap();
        assert_eq!(rows[0]["v"], want, "{sql}");
        // PostgreSQL reads the same value back.
        if let (Some(text), Some((_, ty))) = (want.as_str(), sql.rsplit_once("::")) {
            let same: bool = db.select_one(&format!("SELECT '{text}'::{ty} = {sql}"), NONE).await.unwrap().unwrap();
            assert!(same, "{text}");
        }
    }
    run(db, "DROP TABLE IF EXISTS r_lists").await;
    run(db, "CREATE TABLE r_lists (id INT, grid INT[], texts TEXT[], docs JSONB[], bits BYTEA)").await;
    db.clear_schema_cache();
    let row = json!({ "id": 1, "grid": [[1, 2], [3, null]], "texts": ["a\"\\,{}", null, "NULL"], "docs": [{ "a": [1] }, "x", 5, [1]] });
    db.table("r_lists").insert(&row).await.unwrap();
    let back: serde_json::Value = db.table("r_lists").select(&["id", "grid", "texts", "docs"]).first().await.unwrap().unwrap();
    assert_eq!(back, row);
}

#[tokio::test]
async fn on_postgres() {
    let Ok(url) = std::env::var("CHY_TEST_POSTGRES_URL") else {
        eprintln!("skipped: set CHY_TEST_POSTGRES_URL to run against PostgreSQL");
        return;
    };
    let db = Db::connect(&url).await.unwrap();
    all(db.clone()).await;
    run(&db, "DROP TABLE IF EXISTS r_lists").await;
    run(&db, "DROP TYPE IF EXISTS r_mood").await;
    run(&db, "CREATE TYPE r_mood AS ENUM ('sad', 'happy')").await;
    postgres_types(&db).await;

    // After a failed statement PostgreSQL saves nothing: a commit must say so.
    let rows = || db.table("r_rows").where_("team_id", 60);
    let lost = db
        .transaction(|tx| async move {
            tx.table("r_rows").insert(&json!({ "team_id": 60 })).await?;
            let _ = tx.table("nowhere").count().await;
            Ok(())
        })
        .await;
    assert!(lost.unwrap_err().to_string().contains("was not saved"));
    assert_eq!(rows().count().await.unwrap(), 0);
    db.transaction(|tx| async move {
        tx.table("r_rows").insert(&json!({ "team_id": 60 })).await?;
        let failed: Result<i64> = tx.transaction(|inner| async move { inner.table("nowhere").count().await }).await;
        assert!(failed.is_err());
        Ok(())
    })
    .await
    .unwrap();
    assert_eq!(rows().count().await.unwrap(), 1);

    // A key that the column can't hold belongs to no row.
    run(&db, "DROP TABLE IF EXISTS r_tickets").await;
    run(&db, "CREATE TABLE r_tickets (id UUID PRIMARY KEY DEFAULT gen_random_uuid(), seat TEXT NOT NULL)").await;
    db.clear_schema_cache();
    let ticket = Ticket::on(&db).create(&json!({ "seat": "A1" })).await.unwrap();
    assert_eq!(Ticket::on(&db).find(ticket.id.to_uppercase()).await.unwrap().seat, "A1");
    for id in ["abc", "", "a\0b"] {
        assert_eq!(Ticket::on(&db).find(id).await.unwrap_err().status().as_u16(), 404, "{id:?}");
        assert_eq!(db.table("r_rows").find::<serde_json::Value>(id).await.unwrap_err().status().as_u16(), 404, "{id:?}");
    }
    assert_eq!(db.table("r_rows").find::<serde_json::Value>("99999999999999999999").await.unwrap_err().status().as_u16(), 404);

    // A price written as a float can use the index.
    run(&db, "CREATE INDEX ON r_rows (amount)").await;
    let plan: Vec<String> = db
        .transaction(|tx| async move {
            tx.execute("SET LOCAL enable_seqscan = off", NONE).await?;
            tx.select("EXPLAIN SELECT * FROM r_rows WHERE amount = $1::\"numeric\"", ["1.5"]).await
        })
        .await
        .unwrap();
    assert!(plan.join("\n").contains("Index"), "{plan:?}");
}

#[tokio::test]
async fn on_mysql() {
    let Ok(url) = std::env::var("CHY_TEST_MYSQL_URL") else {
        eprintln!("skipped: set CHY_TEST_MYSQL_URL to run against MySQL");
        return;
    };
    let db = Db::connect(&url).await.unwrap();
    all(db.clone()).await;

    // Real bytes stay bytes, also next to MariaDB's JSON, which has the same type name.
    run(&db, "DROP TABLE IF EXISTS r_blobs").await;
    run(&db, "CREATE TABLE r_blobs (a LONGBLOB, b BLOB, c JSON, d VARCHAR(20) COLLATE utf8mb4_bin)").await;
    run(&db, "INSERT INTO r_blobs VALUES ('[1]', 'x', '[1]', 'text')").await;
    let row: Blob = db.table("r_blobs").first().await.unwrap().unwrap();
    assert_eq!((row.a, row.b, row.c, row.d.as_str()), (b"[1]".to_vec(), b"x".to_vec(), vec![1], "text"));
    let text: serde_json::Value = db.table("r_blobs").select(&["d"]).first().await.unwrap().unwrap();
    assert_eq!(text["d"], "text");

    // To end a deadlock, MySQL undoes the whole transaction: nothing after it may be saved on its own.
    for id in [1, 2] {
        db.table("r_rows").insert(&json!({ "id": 5000 + id, "team_id": 70 })).await.unwrap();
    }
    let gate = std::sync::Arc::new(tokio::sync::Barrier::new(2));
    let side = |first: i64, second: i64| {
        let (db, gate) = (db.clone(), gate.clone());
        async move {
            db.transaction(|tx| async move {
                let touch = |id: i64| tx.table("r_rows").where_("id", 5000 + id);
                touch(first).increment("amount", 1).await?;
                gate.wait().await;
                let _ = touch(second).increment("amount", 1).await;
                let _ = tx.table("r_rows").insert(&json!({ "team_id": 71 })).await;
                Ok(())
            })
            .await
        }
    };
    let (a, b) = tokio::join!(side(1, 2), side(2, 1));
    let lost = [&a, &b].into_iter().filter(|done| done.is_err()).count();
    assert_eq!(lost, 1, "{a:?} {b:?}");
    assert!(a.and(b).unwrap_err().to_string().contains("deadlock"));
    assert_eq!(db.table("r_rows").where_("team_id", 71).count().await.unwrap(), 1, "the undone side saved a part");
}

#[derive(Deserialize)]
struct Blob {
    a: Vec<u8>,
    b: Vec<u8>,
    c: Vec<i64>,
    d: String,
}
