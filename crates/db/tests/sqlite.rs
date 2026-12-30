//! End-to-end database tests on in-memory SQLite.

use chyabrung_db::*;
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
struct User {
    id: i64,
    name: String,
    email: String,
    active: bool,
    created_at: Option<String>,
    updated_at: Option<String>,
}

impl ModelHooks for User {}

impl Model for User {
    const TABLE: &'static str = "users";
    const PRIMARY_KEY: &'static str = "id";
    const TIMESTAMPS: bool = true;
    fn columns() -> &'static [&'static str] {
        &["id", "name", "email", "active", "created_at", "updated_at"]
    }
    fn primary_key_value(&self) -> Value {
        self.id.into()
    }
}

impl Factory for User {
    fn definition(f: &mut Faker) -> Self {
        User { id: 0, name: f.name(), email: f.email(), active: true, created_at: None, updated_at: None }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
struct Post {
    id: i64,
    user_id: i64,
    title: String,
    tags: Vec<String>,
    deleted_at: Option<String>,
}

impl ModelHooks for Post {}

impl Model for Post {
    const TABLE: &'static str = "posts";
    const PRIMARY_KEY: &'static str = "id";
    const SOFT_DELETES: bool = true;
    fn columns() -> &'static [&'static str] {
        &["id", "user_id", "title", "tags", "deleted_at"]
    }
    fn primary_key_value(&self) -> Value {
        self.id.into()
    }
}

fn create_users(s: &mut Schema) {
    s.create("users", |t| {
        t.id();
        t.string("name");
        t.string("email").unique();
        t.boolean("active").default(true);
        t.timestamps();
    });
}

fn drop_users(s: &mut Schema) {
    s.drop("users");
}

fn create_posts(s: &mut Schema) {
    s.create("posts", |t| {
        t.id();
        t.foreign_id("user_id").constrained().index();
        t.string("title");
        t.json("tags").default("[]");
        t.soft_deletes();
    });
}

fn drop_posts(s: &mut Schema) {
    s.drop("posts");
}

fn migrator() -> Migrator {
    Migrator::new()
        .add("20240101000000_create_users", create_users, drop_users)
        .add("20240102000000_create_posts", create_posts, drop_posts)
}

async fn setup() -> Db {
    let db = Db::memory().await.unwrap();
    let applied = migrator().run(&db).await.unwrap();
    assert_eq!(applied.len(), 2);
    db
}

#[tokio::test]
async fn query_builder_crud() {
    let db = setup().await;
    let id = db.table("users").insert_get_id(&json!({"name": "Ann", "email": "ann@x.io"})).await.unwrap();
    db.table("users").insert(&json!({"name": "Bob", "email": "bob@x.io", "active": false})).await.unwrap();
    assert_eq!(id, 1);

    let u: User = db.table("users").find(id).await.unwrap();
    assert_eq!(u.name, "Ann");
    assert!(u.active);

    let missing = db.table("users").find::<User>(999).await.unwrap_err();
    assert_eq!(missing.status().as_u16(), 404);

    let active: Vec<User> = db.table("users").where_("active", true).get().await.unwrap();
    assert_eq!(active.len(), 1);
    assert_eq!(db.table("users").count().await.unwrap(), 2);
    assert!(db.table("users").where_like("email", "%bob%").exists().await.unwrap());

    let names: Vec<String> = db.table("users").order_by_desc("name").pluck("name").await.unwrap();
    assert_eq!(names, vec!["Bob", "Ann"]);

    let n = db.table("users").where_("name", "Bob").update(&json!({"active": true})).await.unwrap();
    assert_eq!(n, 1);
    assert_eq!(db.table("users").where_("active", true).count().await.unwrap(), 2);

    let dup = db.table("users").insert(&json!({"name": "X", "email": "ann@x.io"})).await.unwrap_err();
    assert_eq!(dup.status().as_u16(), 409);

    assert_eq!(db.table("users").where_in("id", [1, 2]).delete().await.unwrap(), 2);
    assert_eq!(db.table("users").count().await.unwrap(), 0);
}

#[tokio::test]
async fn pagination_and_raw() {
    let db = setup().await;
    for i in 0..25 {
        db.table("users").insert(&json!({"name": format!("u{i:02}"), "email": format!("u{i}@x.io")})).await.unwrap();
    }
    let page: Page<User> = db.table("users").order_by("name").paginate(3, 10).await.unwrap();
    assert_eq!((page.total, page.last_page, page.data.len()), (25, 3, 5));
    assert_eq!(page.data[0].name, "u20");
    assert!(!page.has_more());

    let rows: Vec<(i64, String)> =
        db.select("SELECT id, name FROM users WHERE name = ?", ["u03"]).await.unwrap();
    assert_eq!(rows[0].1, "u03");
}

#[tokio::test]
async fn transactions_commit_and_rollback() {
    let db = setup().await;
    let r: chyabrung_core::Result<()> = db
        .transaction(|tx| async move {
            tx.table("users").insert(&json!({"name": "A", "email": "a@x.io"})).await?;
            Err(chyabrung_core::Error::bad_request("abort"))
        })
        .await;
    assert!(r.is_err());
    assert_eq!(db.table("users").count().await.unwrap(), 0);

    db.transaction(|tx| async move {
        tx.table("users").insert(&json!({"name": "A", "email": "a@x.io"})).await?;
        Ok(())
    })
    .await
    .unwrap();
    assert_eq!(db.table("users").count().await.unwrap(), 1);
}

#[tokio::test]
async fn models_and_relationships() {
    let db = setup().await;
    let ann = User::on(&db).create(&json!({"name": "Ann", "email": "ann@x.io"})).await.unwrap();
    assert!(ann.created_at.is_some());
    for t in ["One", "Two"] {
        Post::on(&db).create(&json!({"user_id": ann.id, "title": t, "tags": ["rust", "web"]})).await.unwrap();
    }
    // Relation queries use the current database: `db.scope` sets it here.
    let posts = db.scope(async {
        let posts = relation::has::<Post>("user_id", ann.primary_key_value()).order_by("title").get().await.unwrap();
        assert_eq!(posts.len(), 2);
        assert_eq!(posts[0].tags, vec!["rust", "web"]);
        let author: Option<User> = relation::belongs_to::<User>("id", posts[0].user_id.into()).first().await.unwrap();
        assert_eq!(author.map(|a| a.name), Some("Ann".to_string()));

        // creating through a relation fills its key
        let third = relation::has::<Post>("user_id", ann.primary_key_value())
            .create(&json!({"title": "Three", "tags": []}))
            .await
            .unwrap();
        assert_eq!(third.user_id, ann.id);
        third.force_delete().await.unwrap();
        posts
    })
    .await;

    // save and soft delete
    let mut a = ann.clone();
    a.name = "Annie".into();
    a.save_on(&db).await.unwrap();
    assert_eq!(User::on(&db).find(ann.id).await.unwrap().name, "Annie");

    posts[0].delete_on(&db).await.unwrap();
    assert_eq!(Post::on(&db).count().await.unwrap(), 1);
    assert_eq!(Post::on(&db).with_trashed().count().await.unwrap(), 2);
    assert_eq!(Post::on(&db).only_trashed().count().await.unwrap(), 1);
    let err = Post::on(&db).find(posts[0].id).await.unwrap_err();
    assert!(err.message().contains("Post"));
}

#[tokio::test]
async fn unique_slugs() {
    #[derive(Debug, Clone, Serialize, Deserialize)]
    struct Page {
        id: i64,
        site: i64,
        slug: String,
        deleted_at: Option<String>,
    }
    impl ModelHooks for Page {
        fn global_scope(q: QueryBuilder) -> QueryBuilder {
            q.where_("site", 1)
        }
    }
    impl Model for Page {
        const TABLE: &'static str = "pages";
        const PRIMARY_KEY: &'static str = "id";
        const SOFT_DELETES: bool = true;
        fn columns() -> &'static [&'static str] {
            &["id", "site", "slug", "deleted_at"]
        }
        fn primary_key_value(&self) -> Value {
            self.id.into()
        }
    }
    fn up(s: &mut Schema) {
        s.create("pages", |t| {
            t.id();
            t.big_integer("site");
            t.string("slug").unique();
            t.soft_deletes();
        });
    }
    fn down(s: &mut Schema) {
        s.drop("pages");
    }
    let db = Db::memory().await.unwrap();
    Migrator::new().add("20240101000000_create_pages", up, down).run(&db).await.unwrap();
    let pages = Page::on(&db);
    let add = |site: i64, slug: String| Page::on(&db).create(&json!({ "site": site, "slug": slug }));

    for expected in ["hello-world", "hello-world-2", "hello-world-3"] {
        let slug = pages.unique_slug("Hello World!").await.unwrap();
        assert_eq!(slug, expected);
        add(1, slug).await.unwrap();
    }
    assert_eq!(pages.unique_slug("Hello").await.unwrap(), "hello", "part of another slug is not taken");

    // Deleted rows and rows of another scope still hold their slug.
    pages.clone().where_("slug", "hello-world-2").first_or_fail().await.unwrap().delete_on(&db).await.unwrap();
    assert_eq!(pages.unique_slug("Hello World").await.unwrap(), "hello-world-4");
    db.table("pages").insert(&json!({ "site": 2, "slug": "other" })).await.unwrap();
    assert_eq!(pages.unique_slug("Other").await.unwrap(), "other-2");
    assert_eq!(pages.clone().where_("site", 1).unique_slug("Other").await.unwrap(), "other", "a query limits the rows");

    assert_eq!(pages.unique_slug("!!!").await.unwrap(), "page", "a title without letters");
    let long = pages.unique_slug(&"long title ".repeat(100)).await.unwrap();
    assert!(long.chars().count() <= 200 && !long.ends_with('-'), "{long}");
    db.scope(async { assert_eq!(Page::unique_slug("Hello World").await.unwrap(), "hello-world-4") }).await;

    db.table("pages").insert_many(&(1..=50).map(|n| json!({ "site": 1, "slug": if n == 1 { "a".into() } else { format!("a-{n}") } })).collect::<Vec<_>>()).await.unwrap();
    let random = pages.unique_slug("A").await.unwrap();
    assert!(random.len() == 10 && random.starts_with("a-"), "{random}");
}

#[tokio::test]
async fn factories_and_seeders() {
    let db = setup().await;
    let users = User::factory().count(5).state(|u| u.active = false).create(&db).await.unwrap();
    assert_eq!(users.len(), 5);
    assert!(users.iter().all(|u| !u.active && u.id > 0));

    struct DemoSeeder;
    #[async_trait]
    impl Seeder for DemoSeeder {
        async fn run(&self, db: &Db) -> chyabrung_core::Result<()> {
            User::factory().count(3).create(db).await.map(|_| ())
        }
    }
    run_seeders(&db, &[&DemoSeeder]).await.unwrap();
    assert_eq!(User::on(&db).count().await.unwrap(), 8);
}

#[tokio::test]
async fn factories_save_every_value() {
    #[derive(Debug, Clone, Serialize, Deserialize)]
    struct Member {
        id: i64,
        role: String,
        created_at: Option<String>,
        updated_at: Option<String>,
        deleted_at: Option<String>,
    }
    impl ModelHooks for Member {}
    impl Model for Member {
        const TABLE: &'static str = "members";
        const PRIMARY_KEY: &'static str = "id";
        const TIMESTAMPS: bool = true;
        const SOFT_DELETES: bool = true;
        const GUARDED: &'static [&'static str] = &["role"];
        fn columns() -> &'static [&'static str] {
            &["id", "role", "created_at", "updated_at", "deleted_at"]
        }
        fn primary_key_value(&self) -> Value {
            self.id.into()
        }
    }
    impl Factory for Member {
        fn definition(_: &mut Faker) -> Self {
            Member { id: 0, role: "member".into(), created_at: None, updated_at: None, deleted_at: None }
        }
    }
    fn up(s: &mut Schema) {
        s.create("members", |t| {
            t.id();
            t.string("role").default("none");
            t.timestamps();
            t.soft_deletes();
        });
    }
    fn down(s: &mut Schema) {
        s.drop("members");
    }
    let db = Db::memory().await.unwrap();
    Migrator::new().add("20240101000000_create_members", up, down).run(&db).await.unwrap();

    let plain = Member::factory().create(&db).await.unwrap().remove(0);
    assert_eq!(plain.role, "member");
    assert!(plain.created_at.is_some() && plain.updated_at.is_some(), "empty timestamps are filled");

    let old = "2020-01-02 03:04:05";
    let set = Member::factory()
        .state(move |m| {
            m.role = "admin".into();
            m.created_at = Some(old.into());
            m.deleted_at = Some(old.into());
        })
        .create(&db)
        .await
        .unwrap()
        .remove(0);
    assert_eq!(set.role, "admin", "a guarded column");
    assert!(set.created_at.unwrap().starts_with("2020-01-02"));
    assert!(set.deleted_at.unwrap().starts_with("2020-01-02"));
    assert_eq!(Member::on(&db).count().await.unwrap(), 1);
    assert_eq!(Member::on(&db).only_trashed().count().await.unwrap(), 1);
}

#[tokio::test]
async fn migrations_status_and_rollback() {
    let db = setup().await;
    let m = migrator();
    assert!(m.run(&db).await.unwrap().is_empty(), "already applied");
    let st = m.status(&db).await.unwrap();
    assert!(st.iter().all(|s| s.batch == Some(1)));
    let rolled = m.rollback(&db).await.unwrap();
    assert_eq!(rolled, vec!["20240102000000_create_posts", "20240101000000_create_users"]);
    assert!(db.table("users").count().await.is_err());
    assert_eq!(m.run(&db).await.unwrap().len(), 2);
}

#[tokio::test]
async fn migrations_on_a_file_db() {
    let dir = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}", dir.path().join("data/app.db").display()).replace('\\', "/");
    let db = Db::connect(&url).await.unwrap(); // creates data/
    fn up(s: &mut Schema) {
        s.create("t", |t| {
            t.id();
            t.text("v");
        });
    }
    fn down(s: &mut Schema) {
        s.drop("t");
    }
    let m = Migrator::new().add("001_t", up, down);
    assert_eq!(m.run(&db).await.unwrap(), vec!["001_t"]);
    db.execute("INSERT INTO t (v) VALUES (?)", ["hello"]).await.unwrap();
    let v: Option<String> = db.select_one("SELECT v FROM t", Vec::<Value>::new()).await.unwrap();
    assert_eq!(v.as_deref(), Some("hello"));
    assert_eq!(m.rollback(&db).await.unwrap(), vec!["001_t"]);
    db.close().await;
}

#[tokio::test]
async fn disconnected_db_gives_503() {
    let db = Db::disconnected("DATABASE_URL is not set");
    let e = db.table("users").count().await.unwrap_err();
    assert_eq!(e.status().as_u16(), 503);
    assert!(e.message().contains("DATABASE_URL"));
}
