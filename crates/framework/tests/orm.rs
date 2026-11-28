//! ORM integration tests. Always run on in-memory SQLite; also run on real
//! servers when `CHY_TEST_POSTGRES_URL` / `CHY_TEST_MYSQL_URL` are set
//! (the tables listed in `reset` are dropped and recreated).

use chyabrung::db::{Dialect, ModelHooks, QueryBuilder};
use chyabrung::prelude::*;
use std::sync::atomic::{AtomicUsize, Ordering};

// ---- models -------------------------------------------------------------------

#[model(guarded = ["role"])]
struct User {
    id: i64,
    name: String,
    email: String,
    role: String,
    active: bool,
    settings: Option<serde_json::Value>,
    created_at: Option<Timestamp>,
    updated_at: Option<Timestamp>,
    deleted_at: Option<String>,
    #[has_many]
    posts: Vec<Post>,
    #[has_one]
    profile: Option<Profile>,
    #[belongs_to_many]
    roles: Vec<Role>,
    posts_count: Option<i64>,
}

#[model]
struct Profile {
    id: i64,
    user_id: i64,
    bio: String,
}

static POSTS_CREATED: AtomicUsize = AtomicUsize::new(0);

#[model(hooks)]
struct Post {
    id: i64,
    user_id: i64,
    title: String,
    slug: String,
    published: bool,
    published_at: Option<String>,
    price: Option<String>,
    created_at: Option<String>,
    updated_at: Option<String>,
    #[belongs_to]
    author: Option<User>,
    #[morph_many(name = "commentable")]
    comments: Vec<Comment>,
}

impl ModelHooks for Post {
    async fn creating(data: &mut serde_json::Value, _db: &Db) -> Result<()> {
        let title = data["title"].as_str().unwrap_or_default().to_string();
        if title == "forbidden" {
            return Err(Error::unprocessable("forbidden title"));
        }
        data["slug"] = title.to_lowercase().replace(' ', "-").into();
        Ok(())
    }
    async fn created(&self, _db: &Db) -> Result<()> {
        POSTS_CREATED.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

/// The same `posts` table seen through a global scope.
#[model(table = "posts", hooks)]
struct PublishedPost {
    id: i64,
    title: String,
    published: bool,
}

impl ModelHooks for PublishedPost {
    fn global_scope(q: QueryBuilder) -> QueryBuilder {
        q.where_("published", true)
    }
}

#[model]
struct Comment {
    id: i64,
    #[morph_to]
    commentable_type: String,
    commentable_id: i64,
    body: String,
}

#[model]
struct Video {
    id: i64,
    title: String,
    #[morph_many(name = "commentable")]
    comments: Vec<Comment>,
}

#[model]
struct Role {
    id: i64,
    name: String,
}

#[model(fillable = ["name"])]
struct Tag {
    id: i64,
    name: String,
    uses: i64,
}

fn published(q: chyabrung::db::ModelQuery<Post>) -> chyabrung::db::ModelQuery<Post> {
    q.where_("published", true)
}

// ---- schema ---------------------------------------------------------------------

async fn reset(db: &Db) {
    let mut s = Schema::new(db.dialect());
    for t in ["role_user", "comments", "posts", "profiles", "roles", "videos", "tags", "tokens", "users"] {
        s.drop_if_exists(t);
    }
    s.create("users", |t| {
        t.id();
        t.string("name");
        t.string("email").unique();
        t.string_len("role", 20).default("user");
        t.boolean("active").default(true);
        t.json("settings").nullable();
        t.timestamps();
        t.soft_deletes();
    });
    s.create("profiles", |t| {
        t.id();
        t.foreign_id("user_id").references("users", "id").on_delete("cascade");
        t.text("bio");
    });
    s.create("posts", |t| {
        t.id();
        t.foreign_id("user_id").references("users", "id").on_delete("cascade").index();
        t.string("title");
        t.string("slug");
        t.boolean("published").default(false);
        t.timestamp("published_at").nullable();
        t.decimal("price", 10, 2).nullable();
        t.timestamps();
    });
    s.create("comments", |t| {
        t.id();
        t.string("commentable_type");
        t.big_integer("commentable_id");
        t.text("body");
        t.index_on(&["commentable_type", "commentable_id"]);
    });
    s.create("videos", |t| {
        t.id();
        t.string("title");
    });
    s.create("roles", |t| {
        t.id();
        t.string("name");
    });
    s.create("role_user", |t| {
        t.foreign_id("user_id");
        t.foreign_id("role_id");
    });
    s.create("tags", |t| {
        t.id();
        t.string("name").unique();
        t.big_integer("uses").default(0);
    });
    s.create("tokens", |t| {
        t.id();
        t.uuid("token");
        t.date("expires_on");
    });
    for st in s.statements() {
        db.execute(st, Vec::<Value>::new()).await.unwrap_or_else(|e| panic!("{st}: {e}"));
    }
    db.clear_schema_cache();
}

// ---- the scenario ------------------------------------------------------------------

async fn scenario(db: Db) {
    reset(&db).await;
    let d = db.dialect();

    // Mass assignment: `role` is guarded; force_create bypasses it.
    let ann = User::on(&db).create(&json!({"name": "Ann", "email": "ann@x.io", "role": "admin", "settings": {"theme": "dark", "n": 3}}))
        .await
        .unwrap();
    assert_eq!(ann.role, "user", "guarded column ignored");
    assert!(ann.active);
    assert_eq!(ann.settings, Some(json!({"theme": "dark", "n": 3})), "{d:?} json column");
    let created = ann.created_at.expect("created_at is set");
    assert!(created <= Timestamp::now() && created.ago() == "just now", "{d:?} timestamp: {created}");
    let backdated = User::on(&db).create(&json!({"name": "Old", "email": "old@x.io", "created_at": "2001-01-01T00:00:00Z"})).await.unwrap();
    assert!(backdated.created_at.unwrap().format("%Y") != "2001", "created_at is not taken from input");
    backdated.force_delete_on(&db).await.unwrap();
    let admin = User::on(&db).force_create(&json!({"name": "Root", "email": "root@x.io", "role": "admin"})).await.unwrap();
    assert_eq!(admin.role, "admin");
    let bob = User::on(&db).create(&json!({"name": "Bob", "email": "bob@x.io"})).await.unwrap();

    // fill + save.
    let mut b = bob.clone();
    b.fill(&json!({"name": "Bobby", "role": "admin"})).unwrap();
    b.save_on(&db).await.unwrap();
    let b = User::on(&db).find(bob.id).await.unwrap();
    assert_eq!((b.name.as_str(), b.role.as_str()), ("Bobby", "user"));

    // Hooks: slug is generated, `created` runs, `creating` can cancel.
    let before = POSTS_CREATED.load(Ordering::SeqCst);
    let p1 = Post::on(&db).create(&json!({"user_id": ann.id, "title": "Hello World", "published": true, "published_at": "2024-05-01T10:00:00Z", "price": "19.99"}))
        .await
        .unwrap();
    assert_eq!(p1.slug, "hello-world");
    assert_eq!(p1.price.as_deref(), Some("19.99"), "{d:?} decimal");
    assert!(p1.published_at.as_deref().unwrap_or_default().starts_with("2024-05-01T10:00:00"), "{d:?} timestamp: {:?}", p1.published_at);
    let p2 = Post::on(&db).create(&json!({"user_id": ann.id, "title": "Draft"})).await.unwrap();
    let p3 = Post::on(&db).create(&json!({"user_id": bob.id, "title": "Bob Post", "published": true})).await.unwrap();
    assert_eq!(POSTS_CREATED.load(Ordering::SeqCst) - before, 3);
    let err = Post::on(&db).create(&json!({"user_id": ann.id, "title": "forbidden"})).await.unwrap_err();
    assert_eq!(err.status().as_u16(), 422);

    // Profiles, roles, comments (polymorphic).
    Profile::on(&db).create(&json!({"user_id": ann.id, "bio": "Drummer"})).await.unwrap();
    let editor = Role::on(&db).create(&json!({"name": "editor"})).await.unwrap();
    let writer = Role::on(&db).create(&json!({"name": "writer"})).await.unwrap();
    db.table("role_user")
        .insert_many(&[json!({"user_id": ann.id, "role_id": editor.id}), json!({"user_id": ann.id, "role_id": writer.id}), json!({"user_id": bob.id, "role_id": writer.id})])
        .await
        .unwrap();
    let video = Video::on(&db).create(&json!({"title": "Drum solo"})).await.unwrap();
    for (ty, id, body) in [("posts", p1.id, "Nice post"), ("posts", p1.id, "+1"), ("videos", video.id, "Great video"), ("posts", p3.id, "Hi Bob")] {
        Comment::on(&db).create(&json!({"commentable_type": ty, "commentable_id": id, "body": body})).await.unwrap();
    }

    // Nested eager loading.
    let users = User::on(&db).with(&["posts.comments", "posts.author", "profile", "roles"]).order_by("id").get().await.unwrap();
    let a = &users[0];
    assert_eq!(a.name, "Ann");
    assert_eq!(a.posts.len(), 2);
    let hello = a.posts.iter().find(|p| p.id == p1.id).unwrap();
    assert_eq!(hello.comments.len(), 2, "{d:?} morph_many nested");
    assert_eq!(hello.author.as_ref().map(|u| u.name.as_str()), Some("Ann"));
    assert_eq!(a.profile.as_ref().map(|p| p.bio.as_str()), Some("Drummer"));
    let mut role_names: Vec<&str> = a.roles.iter().map(|r| r.name.as_str()).collect();
    role_names.sort();
    assert_eq!(role_names, ["editor", "writer"]);
    let root = users.iter().find(|u| u.id == admin.id).unwrap();
    assert!(root.posts.is_empty() && root.profile.is_none() && root.roles.is_empty());
    let v: Video = Video::on(&db).with(&["comments"]).find(video.id).await.unwrap();
    assert_eq!(v.comments.len(), 1);
    assert!(User::on(&db).with(&["nope"]).get().await.unwrap_err().message().contains("no relation `nope`"));
    let typo = User::on(&db).with(&["post"]).get().await.unwrap_err();
    assert!(typo.message().contains("did you mean `posts`?"), "{}", typo.message());

    // Loading relations on a model already fetched.
    let mut hello = Post::on(&db).find(p1.id).await.unwrap();
    assert!(hello.author.is_none() && hello.comments.is_empty());
    hello.load_on(&db, &["author", "comments"]).await.unwrap();
    assert_eq!(hello.author.as_ref().map(|u| u.name.as_str()), Some("Ann"));
    assert_eq!(hello.comments.len(), 2);
    assert_eq!(hello.slug, "hello-world", "the model's own fields are kept");

    // Counts and existence.
    let counted = User::on(&db).with_count(&["posts"]).order_by("id").get().await.unwrap();
    let counts: Vec<i64> = counted.iter().map(|u| u.posts_count.unwrap_or(-1)).collect();
    assert_eq!(counts, [2, 0, 1]);
    let with_published = User::on(&db).where_has("posts", |q| q.where_("published", true)).order_by("id").get().await.unwrap();
    assert_eq!(with_published.iter().map(|u| u.id).collect::<Vec<_>>(), [ann.id, bob.id]);
    assert_eq!(User::on(&db).doesnt_have("posts").count().await.unwrap(), 1);
    assert_eq!(User::on(&db).has("roles").count().await.unwrap(), 2);
    assert_eq!(Post::on(&db).where_has("comments", |q| q.where_like("body", "%Bob%")).count().await.unwrap(), 1);

    // Polymorphic access from both sides.
    let c: Comment = Comment::on(&db).where_("body", "Great video").first_or_fail().await.unwrap();
    db.scope(async {
        assert_eq!(c.commentable::<Video>().await.unwrap().map(|v| v.title), Some("Drum solo".into()));
        assert!(c.commentable::<Post>().await.unwrap().is_none());
    })
    .await;

    // Relation methods: each relation is also a query.
    db.scope(async {
        let titles: Vec<String> = ann.posts().order_by("title").get().await.unwrap().into_iter().map(|p| p.title).collect();
        assert_eq!(titles, ["Draft", "Hello World"]);
        assert_eq!(ann.posts().where_("published", true).count().await.unwrap(), 1);
        assert_eq!(p3.author().first().await.unwrap().map(|u| u.name), Some("Bobby".into()), "belongs_to infers user_id");
        assert_eq!(ann.profile().first().await.unwrap().map(|p| p.bio), Some("Drummer".into()));
        assert_eq!(ann.roles().count().await.unwrap(), 2);
        assert_eq!(bob.roles().get().await.unwrap().into_iter().map(|r| r.name).collect::<Vec<_>>(), ["writer"]);
        assert_eq!(p1.comments().count().await.unwrap(), 2);
        assert_eq!(video.comments().count().await.unwrap(), 1);

        // Creating through a relation fills its keys.
        let p4 = bob.posts().create(&json!({"title": "Via Relation", "user_id": ann.id})).await.unwrap();
        assert_eq!(p4.user_id, bob.id, "relation key wins over input");
        let c = p4.comments().create(&json!({"body": "First"})).await.unwrap();
        assert_eq!((c.commentable_type.as_str(), c.commentable_id), ("posts", p4.id));
        p4.comments().delete().await.unwrap();
        p4.force_delete().await.unwrap();

        // Many-to-many: attach, detach, sync.
        let admin_role = Role::create(&json!({"name": "admin"})).await.unwrap();
        bob.roles().attach(admin_role.id).await.unwrap();
        bob.roles().attach(admin_role.id).await.unwrap();
        assert_eq!(bob.roles().count().await.unwrap(), 2, "attaching twice links once");
        bob.roles().detach(admin_role.id).await.unwrap();
        assert_eq!(bob.roles().count().await.unwrap(), 1);
        bob.roles().sync([editor.id, admin_role.id]).await.unwrap();
        let mut names: Vec<String> = bob.roles().get().await.unwrap().into_iter().map(|r| r.name).collect();
        names.sort();
        assert_eq!(names, ["admin", "editor"]);
        bob.roles().sync([writer.id]).await.unwrap();
        assert_eq!(bob.roles().get().await.unwrap().into_iter().map(|r| r.name).collect::<Vec<_>>(), ["writer"]);
        let err = bob.posts().attach(1).await.unwrap_err();
        assert!(err.message().contains("many-to-many"), "{}", err.message());
        admin_role.force_delete().await.unwrap();

        // `Model::with` starts an eager-loading query.
        let loaded = Post::with(&["author", "comments"]).find(p1.id).await.unwrap();
        assert_eq!(loaded.author.map(|u| u.name), Some("Ann".into()));
        assert_eq!(loaded.comments.len(), 2);
    })
    .await;

    // Scopes and global scopes.
    assert_eq!(Post::on(&db).scope(published).count().await.unwrap(), 2);
    assert_eq!(PublishedPost::on(&db).count().await.unwrap(), 2);
    assert_eq!(PublishedPost::on(&db).without_global_scope().count().await.unwrap(), 3);

    // Query builder: groups, columns, between, subqueries, having, unions.
    let q = db.table("users").where_("active", true).where_group(|q| q.where_("name", "Ann").or_where("name", "Bobby"));
    assert_eq!(q.count().await.unwrap(), 2);
    assert_eq!(db.table("posts").where_column("updated_at", ">=", "created_at").count().await.unwrap(), 3);
    assert_eq!(db.table("posts").where_between("id", p1.id, p2.id).count().await.unwrap(), 2);
    let writers = db.table("role_user").select(&["user_id"]).where_("role_id", writer.id);
    assert_eq!(db.table("users").where_in_query("id", writers).count().await.unwrap(), 2);
    #[derive(Deserialize)]
    struct PerUser {
        user_id: i64,
        n: i64,
    }
    let busy: Vec<PerUser> = db.table("posts").select_raw("user_id, COUNT(*) AS n", []).group_by("user_id").having("COUNT(*)", ">", 1).get().await.unwrap();
    assert_eq!(busy.len(), 1);
    assert_eq!((busy[0].user_id, busy[0].n), (ann.id, 2));
    assert_eq!(db.table("posts").group_by("user_id").select(&["user_id"]).count().await.unwrap(), 2, "count over groups");
    let both = db.table("users").select(&["id"]).where_("id", ann.id).union_all(db.table("users").select(&["id"]).where_("id", bob.id));
    assert_eq!(both.count().await.unwrap(), 2);
    assert!(db.table("users").avg("id").await.unwrap().is_some());

    // Upserts and insert-or-ignore.
    let tags = db.table("tags");
    tags.insert_many(&[json!({"name": "rust", "uses": 1}), json!({"name": "web", "uses": 1})]).await.unwrap();
    tags.upsert(&[json!({"name": "rust", "uses": 5}), json!({"name": "drums", "uses": 2})], &["name"], &["uses"]).await.unwrap();
    let rust: Tag = Tag::on(&db).where_("name", "rust").first_or_fail().await.unwrap();
    assert_eq!(rust.uses, 5);
    assert_eq!(tags.count().await.unwrap(), 3);
    tags.insert_or_ignore(&[json!({"name": "web", "uses": 99}), json!({"name": "new", "uses": 1})]).await.unwrap();
    assert_eq!(tags.count().await.unwrap(), 4);
    assert_eq!(db.table("tags").where_("name", "web").pluck::<i64>("uses").await.unwrap(), [1]);

    // Locking inside a transaction (no-op on SQLite).
    db.transaction(|tx| async move {
        let t: Tag = Tag::on(&tx).where_("name", "rust").lock_for_update().first_or_fail().await?;
        tx.table("tags").where_("id", t.id).increment("uses", 1).await?;
        Ok(())
    })
    .await
    .unwrap();
    assert_eq!(Tag::on(&db).where_("name", "rust").first_or_fail().await.unwrap().uses, 6);

    // Chunking.
    let mut seen = Vec::new();
    let n = User::on(&db).chunk(2, |batch| {
        seen.extend(batch.into_iter().map(|u| u.id));
        async { Ok(()) }
    }).await.unwrap();
    assert_eq!(n, 3);
    assert_eq!(seen, [ann.id, admin.id, bob.id]);
    let mut batches = 0;
    db.table("tags").order_by("id").chunk(3, |_rows: Vec<serde_json::Value>| {
        batches += 1;
        async { Ok(()) }
    }).await.unwrap();
    assert_eq!(batches, 2);

    // Soft deletes hide the user from relations and queries; restore brings them back.
    bob.delete_on(&db).await.unwrap();
    let p3_loaded: Post = Post::on(&db).with(&["author"]).find(p3.id).await.unwrap();
    assert!(p3_loaded.author.is_none(), "soft-deleted author hidden");
    assert_eq!(User::on(&db).count().await.unwrap(), 2);
    bob.restore_on(&db).await.unwrap();
    assert_eq!(User::on(&db).count().await.unwrap(), 3);

    // Native types: UUID and DATE round-trip as text.
    let uuid = "7c9e6679-7425-40de-944b-e07fc1f90ae7";
    db.table("tokens").insert(&json!({"token": uuid, "expires_on": "2030-01-31"})).await.unwrap();
    #[derive(Deserialize)]
    struct Token {
        token: String,
        expires_on: String,
    }
    let t: Token = db.table("tokens").where_("token", uuid).first_or_fail().await.unwrap();
    assert_eq!((t.token.as_str(), t.expires_on.as_str()), (uuid, "2030-01-31"), "{d:?} uuid/date");

    // The dev query log records what a request ran.
    let log = chyabrung::debug::QueryLog::default();
    chyabrung::debug::collect_queries(log.clone(), async { db.table("users").count().await.unwrap() }).await;
    let queries = log.lock().unwrap().clone();
    assert!(queries.iter().any(|q| q.sql.contains("COUNT(*)")), "{queries:?}");

    if d == Dialect::Postgres {
        // Postgres-only: arrays and JSONB containment through raw SQL.
        let tags: Vec<String> = db.select("SELECT ARRAY['a','b']::text[] AS tags", Vec::<Value>::new()).await.map(|r: Vec<serde_json::Value>| {
            r[0]["tags"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect()
        }).unwrap();
        assert_eq!(tags, ["a", "b"]);
        let dark = db.table("users").where_raw("settings @> ?::jsonb", [Value::from(r#"{"theme":"dark"}"#)]).count().await.unwrap();
        assert_eq!(dark, 1);
    }
}

#[tokio::test]
async fn orm_on_sqlite() {
    scenario(Db::memory().await.unwrap()).await;
}

#[tokio::test]
async fn orm_on_postgres() {
    let Ok(url) = std::env::var("CHY_TEST_POSTGRES_URL") else {
        eprintln!("skipped: set CHY_TEST_POSTGRES_URL to run against PostgreSQL");
        return;
    };
    scenario(Db::connect(&url).await.unwrap()).await;
}

#[tokio::test]
async fn orm_on_mysql() {
    let Ok(url) = std::env::var("CHY_TEST_MYSQL_URL") else {
        eprintln!("skipped: set CHY_TEST_MYSQL_URL to run against MySQL");
        return;
    };
    scenario(Db::connect(&url).await.unwrap()).await;
}
