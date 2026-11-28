//! Full-text search on each database's own engine. Always runs on in-memory
//! SQLite; also runs on real servers when `CHY_TEST_POSTGRES_URL` /
//! `CHY_TEST_MYSQL_URL` are set (the `articles` table is dropped and recreated).

use chyabrung::db::Dialect;
use chyabrung::prelude::*;

#[derive(Debug, Clone, Serialize, Deserialize, Model)]
#[model(soft_deletes, searchable = "title, body")]
struct Article {
    id: i64,
    title: String,
    body: Option<String>,
    published: bool,
    deleted_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Model)]
struct Note {
    id: i64,
    text: String,
}

async fn reset(db: &Db) {
    let mut s = Schema::new(db.dialect());
    s.drop_search_index("articles");
    s.drop_if_exists("articles");
    s.create("articles", |t| {
        t.id();
        t.string("title");
        t.text("body").nullable();
        t.boolean("published").default(true);
        t.soft_deletes();
    });
    for stmt in s.into_statements() {
        // MySQL has no `DROP INDEX IF EXISTS`; it fails harmlessly on a fresh table.
        if let Err(e) = db.execute_script(&stmt).await {
            assert!(stmt.contains("DROP INDEX"), "{stmt}: {e}");
        }
    }
}

async fn search_index(db: &Db) {
    let mut s = Schema::new(db.dialect());
    s.search_index("articles", &["title", "body"]);
    for stmt in s.into_statements() {
        db.execute_script(&stmt).await.unwrap();
    }
}

fn titles(v: &[Article]) -> Vec<&str> {
    v.iter().map(|a| a.title.as_str()).collect()
}

async fn scenario(db: Db) {
    reset(&db).await;
    let rows = [
        ("Drum circles in Kathmandu", Some("Every Saturday the drums play by the lake."), true),
        ("Tuning a snare", Some("A short guide to the snare drum."), true),
        ("Mountain trails", Some("Hiking routes around Pokhara."), true),
        ("Draft: drum kit review", None, false),
    ];
    // Some rows exist before the index, to check that it indexes existing data.
    Article::force_create(&db, &serde_json::json!({ "title": rows[0].0, "body": rows[0].1, "published": rows[0].2 }))
        .await
        .unwrap();
    search_index(&db).await;
    for (title, body, published) in &rows[1..] {
        Article::force_create(&db, &serde_json::json!({ "title": title, "body": body, "published": published }))
            .await
            .unwrap();
    }

    // Matches title or body, best match first; stemming finds "drums".
    let hits = Article::search(&db, "drum").get().await.unwrap();
    let mut found = titles(&hits);
    found.sort();
    assert_eq!(found, ["Draft: drum kit review", "Drum circles in Kathmandu", "Tuning a snare"], "{:?}", db.dialect());
    assert!(!found.contains(&"Mountain trails"));

    // Chains like any other query.
    let published = Article::search(&db, "drum").where_("published", true).get().await.unwrap();
    assert_eq!(published.len(), 2);
    let page = Article::search(&db, "drum").paginate(1, 2).await.unwrap();
    assert_eq!(page.total, 3);
    assert_eq!(page.data.len(), 2);

    // Ranking: "snare" appears in both the title and body of one article.
    let ranked = Article::search(&db, "snare drum").get().await.unwrap();
    assert_eq!(titles(&ranked)[0], "Tuning a snare");

    // Updates and deletes stay in sync with the index.
    let mut trail = Article::search(&db, "pokhara").first_or_fail().await.unwrap();
    trail.body = Some("Now about a drum festival.".into());
    trail.save(&db).await.unwrap();
    assert!(Article::search(&db, "pokhara").get().await.unwrap().is_empty());
    assert_eq!(Article::search(&db, "festival").get().await.unwrap().len(), 1);
    trail.force_delete(&db).await.unwrap();
    assert!(Article::search(&db, "festival").get().await.unwrap().is_empty());

    // Soft-deleted rows are excluded like everywhere else.
    let draft = Article::search(&db, "review").first_or_fail().await.unwrap();
    draft.delete(&db).await.unwrap();
    assert_eq!(Article::search(&db, "drum").get().await.unwrap().len(), 2);
    assert_eq!(Article::search(&db, "drum").with_trashed().get().await.unwrap().len(), 3);

    // Hostile input is just text.
    for weird in ["\"", "drum*", "AND OR NOT", "'; DROP TABLE articles; --", "(", "-drum"] {
        Article::search(&db, weird).get().await.unwrap_or_else(|e| panic!("{weird:?}: {}", e.message()));
    }
    // Empty search leaves the query unchanged.
    assert_eq!(Article::search(&db, "  ").get().await.unwrap().len(), 2);

    // Untyped builder.
    let raw: Vec<serde_json::Value> = db.table("articles").search(&["title", "body"], "kathmandu").get().await.unwrap();
    assert_eq!(raw.len(), 1);

    // A model without searchable columns fails with a clear message.
    let err = Note::search(&db, "x").get().await.unwrap_err();
    assert!(err.message().contains("no searchable columns"), "{}", err.message());

    if db.dialect() == Dialect::Postgres {
        // websearch syntax: quoted phrase and exclusion.
        assert_eq!(Article::search(&db, "\"snare drum\"").get().await.unwrap().len(), 1);
        assert_eq!(Article::search(&db, "drum -snare").get().await.unwrap().len(), 1);
    }
}

#[tokio::test]
async fn search_on_sqlite() {
    scenario(Db::memory().await.unwrap()).await;
}

#[tokio::test]
async fn search_on_postgres() {
    let Ok(url) = std::env::var("CHY_TEST_POSTGRES_URL") else {
        eprintln!("skipped: set CHY_TEST_POSTGRES_URL to run against PostgreSQL");
        return;
    };
    scenario(Db::connect(&url).await.unwrap()).await;
}

#[tokio::test]
async fn search_on_mysql() {
    let Ok(url) = std::env::var("CHY_TEST_MYSQL_URL") else {
        eprintln!("skipped: set CHY_TEST_MYSQL_URL to run against MySQL");
        return;
    };
    scenario(Db::connect(&url).await.unwrap()).await;
}
