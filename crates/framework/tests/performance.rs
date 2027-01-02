//! Queries that repeat are found, with the relation that replaces them.

use chyabrung::debug::{collect_queries, QueryLog};
use chyabrung::performance::{check, Kind};
use chyabrung::prelude::*;
use chyabrung_testing::{test_db, TestClient};

#[model]
struct Author {
    id: i64,
    name: String,
}

#[model]
struct Tag {
    id: i64,
    name: String,
}

#[model]
struct Comment {
    id: i64,
    post_id: i64,
}

#[model]
struct Post {
    id: i64,
    author_id: i64,
    #[belongs_to]
    author: Option<Author>,
    #[has_many]
    comments: Vec<Comment>,
    #[belongs_to_many]
    tags: Vec<Tag>,
}

async fn db() -> Db {
    let db = test_db().await;
    for sql in [
        "CREATE TABLE authors (id INTEGER PRIMARY KEY, name TEXT NOT NULL)",
        "CREATE TABLE tags (id INTEGER PRIMARY KEY, name TEXT NOT NULL)",
        "CREATE TABLE comments (id INTEGER PRIMARY KEY, post_id INTEGER NOT NULL)",
        "CREATE TABLE posts (id INTEGER PRIMARY KEY, author_id INTEGER NOT NULL)",
        "CREATE TABLE post_tag (post_id INTEGER NOT NULL, tag_id INTEGER NOT NULL)",
    ] {
        db.execute(sql, Vec::<Value>::new()).await.unwrap();
    }
    for i in 1..=6 {
        db.table("authors").insert(&json!({ "name": format!("Author {i}") })).await.unwrap();
        db.table("posts").insert(&json!({ "author_id": i })).await.unwrap();
    }
    db
}

async fn slow() -> Result<String> {
    let mut names = Vec::new();
    for post in Post::query().get().await? {
        names.extend(post.author().first().await?.map(|a| a.name));
    }
    Ok(names.join(","))
}

async fn fast() -> Result<String> {
    let posts = Post::with(&["author", "comments", "tags"]).get().await?;
    Ok(posts.into_iter().filter_map(|p| p.author).map(|a| a.name).collect::<Vec<_>>().join(","))
}

fn app(db: Db) -> App {
    App::bare().state(db).routes(|route| {
        route.get("/slow", slow);
        route.get("/fast", fast);
    })
}

#[chyabrung::test]
async fn eager_loading_does_not_repeat_queries() {
    let c = TestClient::new(app(db().await));
    c.get("/fast").send().await.assert_ok().assert_see("Author 6").assert_no_repeated_queries().assert_max_queries(4);
    let res = c.get("/slow").send().await.assert_ok();
    assert_eq!(res.queries().len(), 7);
    let message = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| res.assert_no_repeated_queries())).unwrap_err();
    let message = message.downcast_ref::<String>().unwrap();
    assert!(message.contains("Post::with(&[\"author\"])"), "{message}");
    assert!(message.contains("tests/performance.rs:59"), "{message}");
}

#[chyabrung::test]
async fn a_list_is_loaded_with_one_query_per_relation() {
    let db = db().await;
    let mut posts = Post::on(&db).get().await.unwrap();
    let log = QueryLog::default();
    collect_queries(log.clone(), async {
        posts.load_on(&db, &["author", "comments"]).await.unwrap();
        posts.load_query_on(&db, "comments", |q| q.order_by_desc("id").limit(1)).await.unwrap();
        posts.load_missing_on(&db, &["author"]).await.unwrap();
    })
    .await;
    let queries = log.queries();
    assert_eq!(queries.all.len(), 3, "{queries:?}");
    assert!(check(&queries).is_empty());
}

#[chyabrung::test]
async fn every_kind_of_relation_is_named() {
    let db = db().await;
    let posts = Post::on(&db).get().await.unwrap();
    for relation in ["author", "comments", "tags"] {
        let log = QueryLog::default();
        collect_queries(log.clone(), async {
            Post::on(&db).get().await.unwrap();
            for post in &posts {
                match relation {
                    "author" => drop(Author::on(&db).find(post.author_id).await.unwrap()),
                    "comments" => drop(Comment::on(&db).where_("post_id", post.id).get().await.unwrap()),
                    _ => {
                        let tags = Tag::on(&db).join("post_tag", "post_tag.tag_id", "=", "tags.id");
                        tags.where_("post_tag.post_id", post.id).get().await.unwrap();
                    }
                }
            }
        })
        .await;
        let found = check(&log.queries());
        assert_eq!(found.iter().map(|f| f.kind).collect::<Vec<_>>(), [Kind::PerRow], "{found:?}");
        assert!(found[0].fix.contains(&format!("Post::with(&[\"{relation}\"])")), "{}", found[0].fix);
    }
}
