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

struct CreateUsers;
impl Migration for CreateUsers {
    fn name(&self) -> &str {
        "20240101000000_create_users"
    }
    fn up(&self, s: &mut Schema) {
        s.create("users", |t| {
            t.id();
            t.string("name");
            t.string("email").unique();
            t.boolean("active").default(true);
            t.timestamps();
        });
    }
    fn down(&self, s: &mut Schema) {
        s.drop("users");
    }
}

fn migrator() -> Migrator {
    Migrator::new().add(CreateUsers).add_sql(
        "20240102000000_create_posts",
        "CREATE TABLE posts (id INTEGER PRIMARY KEY AUTOINCREMENT, user_id BIGINT NOT NULL REFERENCES users(id), title VARCHAR(255) NOT NULL, tags TEXT NOT NULL DEFAULT '[]', deleted_at VARCHAR(40) NULL);\nCREATE INDEX posts_user ON posts(user_id);",
        "DROP TABLE posts;",
    )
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
    // Relation helpers use the current database: `db.scope` sets it here.
    let posts = db.scope(async {
        let posts = ann.has_many::<Post>("user_id").order_by("title").get().await.unwrap();
        assert_eq!(posts.len(), 2);
        assert_eq!(posts[0].tags, vec!["rust", "web"]);
        let author: Option<User> = posts[0].belongs_to::<User>(posts[0].user_id).await.unwrap();
        assert_eq!(author.map(|a| a.name), Some("Ann".to_string()));
        let first: Option<Post> = ann.has_one::<Post>("user_id").await.unwrap();
        assert!(first.is_some());

        // eager loading
        let users = User::all().await.unwrap();
        let grouped = User::load_many::<Post>(&users, "user_id").await.unwrap();
        assert_eq!(grouped.get(&ann.id.to_string()).map(Vec::len), Some(2));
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
async fn sql_migration_dir_and_file_db() {
    let dir = tempfile::tempdir().unwrap();
    let mdir = dir.path().join("migrations");
    std::fs::create_dir(&mdir).unwrap();
    std::fs::write(mdir.join("001_t.up.sql"), "CREATE TABLE t (id INTEGER PRIMARY KEY, v TEXT);").unwrap();
    std::fs::write(mdir.join("001_t.down.sql"), "DROP TABLE t;").unwrap();
    let url = format!("sqlite://{}", dir.path().join("app.db").display()).replace('\\', "/");
    let db = Db::connect(&url).await.unwrap();
    let m = Migrator::new().dir(&mdir).unwrap();
    assert_eq!(m.run(&db).await.unwrap(), vec!["001_t"]);
    db.execute("INSERT INTO t (v) VALUES (?)", ["hello"]).await.unwrap();
    let v: Option<String> = db.select_one("SELECT v FROM t", Vec::<Value>::new()).await.unwrap();
    assert_eq!(v.as_deref(), Some("hello"));
    db.close().await;
}

#[tokio::test]
async fn disconnected_db_gives_503() {
    let db = Db::disconnected("DATABASE_URL is not set");
    let e = db.table("users").count().await.unwrap_err();
    assert_eq!(e.status().as_u16(), 503);
    assert!(e.message().contains("DATABASE_URL"));
}
