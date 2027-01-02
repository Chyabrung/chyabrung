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
    user_id: i64,
    title: String,
    published: bool,
}

impl ModelHooks for PublishedPost {
    fn global_scope(q: QueryBuilder) -> QueryBuilder {
        q.where_("published", true).order_by_desc("id")
    }
}

/// Every kind of relation to a model with a global scope.
#[model(table = "users")]
struct Reader {
    id: i64,
    #[has_many(foreign_key = "user_id")]
    posts: Vec<PublishedPost>,
    #[belongs_to_many(pivot = "role_user", foreign_pivot_key = "user_id", related_pivot_key = "role_id")]
    roles: Vec<EditorRole>,
    posts_count: Option<i64>,
    roles_count: Option<i64>,
}

#[model(table = "roles", hooks)]
struct EditorRole {
    id: i64,
    name: String,
}

impl ModelHooks for EditorRole {
    fn global_scope(q: QueryBuilder) -> QueryBuilder {
        q.where_("name", "editor").or_where("name", "chief")
    }
}

#[model(table = "comments")]
struct PostComment {
    id: i64,
    commentable_id: i64,
    #[belongs_to(foreign_key = "commentable_id")]
    post: Option<PublishedPost>,
}

#[model]
struct Comment {
    id: i64,
    #[morph_to]
    commentable_type: String,
    commentable_id: i64,
    body: String,
    #[morph_to(name = "commentable")]
    post: Option<Post>,
    #[morph_to(name = "commentable")]
    video: Option<Video>,
}

/// A table that points at itself.
#[model]
struct Node {
    id: i64,
    node_id: Option<i64>,
    name: String,
    #[belongs_to(foreign_key = "node_id")]
    parent: Option<Box<Node>>,
    #[has_many]
    children: Vec<Node>,
    children_count: Option<i64>,
    children_exists: Option<bool>,
}

/// Users with every kind of chosen relation rows and totals.
#[model(table = "users")]
struct Writer {
    id: i64,
    #[serde(skip_serializing)]
    email: String,
    #[has_many(foreign_key = "user_id")]
    entries: Vec<Entry>,
    #[has_one(foreign_key = "user_id")]
    newest: Option<Box<Entry>>,
    #[belongs_to_many(pivot = "role_user", foreign_pivot_key = "user_id", related_pivot_key = "role_id")]
    roles: Vec<Role>,
    entries_exists: Option<bool>,
    entries_sum_price: Option<f64>,
    entries_sum_id: Option<i64>,
    entries_avg_price: Option<f64>,
    entries_min_title: Option<String>,
    entries_max_price: Option<f64>,
}

#[model(table = "posts")]
struct Entry {
    id: i64,
    user_id: i64,
    title: String,
    slug: Option<String>,
    price: Option<String>,
    #[belongs_to(foreign_key = "user_id")]
    writer: Option<Writer>,
    #[morph_many(name = "commentable")]
    comments: Vec<Comment>,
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
    for t in ["nodes", "role_user", "comments", "posts", "profiles", "roles", "videos", "tags", "tokens", "users"] {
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
    s.create("nodes", |t| {
        t.id();
        t.big_integer("node_id").nullable();
        t.string("name");
    });
    s.create("role_user", |t| {
        t.id();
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

/// Choosing, limiting and totalling relation rows.
async fn relations(db: Db) {
    reset(&db).await;
    let d = db.dialect();
    let mut users = Vec::new();
    for name in ["ann", "bob", "cleo"] {
        users.push(User::on(&db).create(&json!({"name": name, "email": format!("{name}@x.io")})).await.unwrap().id);
    }
    let (ann, bob, cleo) = (users[0], users[1], users[2]);
    let mut posts = Vec::new();
    for (user, title, price, published) in
        [(ann, "A1", 1.5, true), (bob, "B1", 10.0, true), (ann, "A2", 2.0, false), (ann, "A3", 3.0, true), (bob, "B2", 20.0, false), (ann, "A4", 4.0, true)]
    {
        posts.push(Post::on(&db).create(&json!({"user_id": user, "title": title, "price": price, "published": published})).await.unwrap().id);
    }
    let roles = [Role::on(&db).create(&json!({"name": "a"})).await.unwrap().id, Role::on(&db).create(&json!({"name": "b"})).await.unwrap().id];
    for (user, role) in [(ann, roles[0]), (ann, roles[1]), (bob, roles[1]), (bob, roles[0])] {
        db.table("role_user").insert(&json!({"user_id": user, "role_id": role})).await.unwrap();
    }
    let video = Video::on(&db).create(&json!({"title": "Solo"})).await.unwrap().id;
    for (ty, id, body) in [("posts", posts[0], "1"), ("posts", posts[0], "2"), ("posts", posts[1], "3"), ("videos", video, "4"), ("posts", 999, "5"), ("posts", posts[0], "6")] {
        Comment::on(&db).create(&json!({"commentable_type": ty, "commentable_id": id, "body": body})).await.unwrap();
    }
    let titles = |w: &Writer| w.entries.iter().map(|e| e.title.clone()).collect::<Vec<_>>().join(",");
    let writers = || Writer::on(&db).order_by("id");

    // Filter and sort; an `or_where` stays inside the relation.
    let w = writers().with_query("entries", |q| q.where_("published", true).order_by_desc("title")).get().await.unwrap();
    assert_eq!(w.iter().map(titles).collect::<Vec<_>>(), ["A4,A3,A1", "B1", ""], "{d:?}");
    let w = writers().with_query("entries", |q| q.where_("title", "A1").or_where("title", "B2")).get().await.unwrap();
    assert_eq!(w.iter().map(titles).collect::<Vec<_>>(), ["A1", "B2", ""], "{d:?}");

    // A limit and offset for each parent.
    let w = writers().with_query("entries", |q| q.order_by_desc("id").limit(2)).get().await.unwrap();
    assert_eq!(w.iter().map(titles).collect::<Vec<_>>(), ["A4,A3", "B2,B1", ""], "{d:?}");
    let w = writers().with_query("entries", |q| q.where_("published", true).order_by("id").offset(1).limit(1)).get().await.unwrap();
    assert_eq!(w.iter().map(titles).collect::<Vec<_>>(), ["A3", "", ""], "{d:?}");
    let w = writers().with_query("entries", |q| q.order_by("id").offset(1)).get().await.unwrap();
    assert_eq!(w.iter().map(titles).collect::<Vec<_>>(), ["A2,A3,A4", "B2", ""], "{d:?}");
    let one = Writer::on(&db).with_query("entries", |q| q.order_by("id").limit(2)).find(ann).await.unwrap();
    assert_eq!(titles(&one), "A1,A2");
    let w = writers().with_query("newest", |q| q.order_by_desc("id")).get().await.unwrap();
    assert_eq!(w.iter().map(|w| w.newest.as_ref().map(|e| e.title.as_str())).collect::<Vec<_>>(), [Some("A4"), Some("B2"), None], "{d:?}");
    // The pivot table has an `id` too.
    let w = writers().with_query("roles", |q| q.where_op("id", ">", 0).order_by_desc("id").limit(1)).get().await.unwrap();
    assert_eq!(w.iter().map(|w| w.roles.iter().map(|r| r.name.as_str()).collect::<String>()).collect::<Vec<_>>(), ["b", "b", ""], "{d:?}");
    let w = writers().with_query("roles", |q| q.select(&["id", "name"]).order_by("name")).get().await.unwrap();
    assert_eq!(w[1].roles.iter().map(|r| r.name.as_str()).collect::<String>(), "ab");

    // Only some columns; the keys come along.
    let w = writers().with_query("entries", |q| q.select(&["title"]).order_by("id")).with(&["entries.comments", "entries.writer"]).get().await.unwrap();
    let first = &w[0].entries[0];
    assert_eq!((first.id, first.user_id, first.title.as_str(), first.slug.as_deref()), (posts[0], ann, "A1", None), "{d:?}");
    assert_eq!(first.comments.len(), 3);
    assert_eq!(first.writer.as_ref().unwrap().email, "ann@x.io", "a field that JSON hides is loaded");
    let lost = writers().with_query("entries", |q| q.select(&["slug"])).get().await.unwrap_err();
    assert!(lost.message().contains("title") && lost.message().contains("Select that column too"), "{}", lost.message());

    // Nested: three levels, with a limit at the last.
    let w = writers().with_query("entries.comments", |q| q.order_by_desc("id").limit(1)).get().await.unwrap();
    let bodies = |w: &Writer| w.entries.iter().flat_map(|e| &e.comments).map(|c| c.body.clone()).collect::<String>();
    assert_eq!(w.iter().map(bodies).collect::<Vec<_>>(), ["6", "3", ""], "{d:?}");
    let typo = writers().with_query("entries.coments", |q| q).get().await.unwrap_err();
    assert!(typo.message().contains("did you mean `comments`?"), "{}", typo.message());
    assert!(writers().with_query("entries", |q| q.distinct().limit(1)).get().await.unwrap_err().message().contains("distinct"));

    // Totals.
    let totals = writers()
        .with_exists(&["entries"])
        .with_sum("entries", "price")
        .with_sum("entries", "id")
        .with_avg("entries", "price")
        .with_min("entries", "title")
        .with_max("entries", "price")
        .get()
        .await
        .unwrap();
    let (a, c) = (&totals[0], &totals[2]);
    assert_eq!((a.entries_exists, a.entries_sum_price, a.entries_avg_price), (Some(true), Some(10.5), Some(2.625)), "{d:?}");
    assert_eq!((a.entries_sum_id, a.entries_min_title.as_deref(), a.entries_max_price), (Some(posts[0] + posts[2] + posts[3] + posts[5]), Some("A1"), Some(4.0)));
    assert_eq!((c.id, c.entries_exists, c.entries_sum_price, c.entries_avg_price), (cleo, Some(false), Some(0.0), None), "{d:?}");
    assert!(c.entries_min_title.is_none() && c.entries_max_price.is_none());
    assert!(writers().with_sum("entry", "price").get().await.unwrap_err().message().contains("no relation `entry`"));

    // The parent of a polymorphic row.
    let comments = Comment::on(&db).with(&["post.author", "video"]).order_by("id").get().await.unwrap();
    let parent = |c: &Comment| match (&c.post, &c.video) {
        (Some(p), None) => format!("{} by {}", p.title, p.author.as_ref().unwrap().name),
        (None, Some(v)) => v.title.clone(),
        _ => "-".into(),
    };
    assert_eq!(comments.iter().map(parent).collect::<Vec<_>>(), ["A1 by ann", "A1 by ann", "B1 by bob", "Solo", "-", "A1 by ann"], "{d:?}");
    assert_eq!(Comment::on(&db).where_has("post", |q| q.where_("title", "A1")).count().await.unwrap(), 3);
    assert_eq!(Comment::on(&db).has("video").count().await.unwrap(), 1);
    db.scope(async {
        assert_eq!(comments[0].post().first().await.unwrap().map(|p| p.title), Some("A1".into()));
        assert!(comments[3].post().first().await.unwrap().is_none());
        assert_eq!(comments[3].video().first().await.unwrap().map(|v| v.title), Some("Solo".into()));
    })
    .await;

    // A list you already have.
    let mut list = writers().get().await.unwrap();
    db.scope(async {
        list.load(&["entries.comments"]).await.unwrap();
        assert_eq!(list.iter().map(bodies).collect::<Vec<_>>(), ["126", "3", ""]);
        list.load_query("entries", |q| q.where_("published", false)).await.unwrap();
        assert_eq!(list.iter().map(titles).collect::<Vec<_>>(), ["A2", "B2", ""]);
        // What is there stays, also in nested relations.
        list.load_missing(&["entries.writer", "roles"]).await.unwrap();
        assert_eq!(list.iter().map(titles).collect::<Vec<_>>(), ["A2", "B2", ""]);
        assert_eq!(list[1].entries[0].writer.as_ref().unwrap().email, "bob@x.io");
        assert_eq!((list[0].roles.len(), list[2].roles.len()), (2, 0));
        assert_eq!(list[0].email, "ann@x.io");
        list[2].entries = vec![list[0].entries[0].clone()];
        list[0].entries.clear();
        list.load_missing(&["entries"]).await.unwrap();
        assert_eq!(list.iter().map(titles).collect::<Vec<_>>(), ["A1,A2,A3,A4", "B2", "A2"], "{d:?} only the empty one is loaded");
        assert!(list.load(&["entris"]).await.unwrap_err().message().contains("did you mean `entries`?"));
        assert!(list.load_query("entris", |q| q).await.is_err());
        assert_eq!(list.len(), 3, "an error keeps the list");
        Vec::<Writer>::new().load(&["entries"]).await.unwrap();

        let mut one = Writer::find(bob).await.unwrap();
        one.load_query("entries", |q| q.order_by_desc("id").limit(1)).await.unwrap();
        one.load_missing(&["entries", "roles"]).await.unwrap();
        assert_eq!((titles(&one).as_str(), one.roles.len()), ("B2", 2));
    })
    .await;

    // A table that points at itself.
    let root = Node::on(&db).create(&json!({"name": "root"})).await.unwrap();
    let leaf = Node::on(&db).create(&json!({"name": "leaf", "node_id": root.id})).await.unwrap();
    Node::on(&db).create(&json!({"name": "twig", "node_id": leaf.id})).await.unwrap();
    let nodes = Node::on(&db).with(&["parent", "children"]).with_count(&["children"]).with_exists(&["children"]).order_by("id").get().await.unwrap();
    let seen = nodes.iter().map(|n| (n.parent.as_ref().map(|p| p.name.as_str()), n.children.len(), n.children_count, n.children_exists)).collect::<Vec<_>>();
    assert_eq!(seen, [(None, 1, Some(1), Some(true)), (Some("root"), 1, Some(1), Some(true)), (Some("leaf"), 0, Some(0), Some(false))], "{d:?}");
    assert_eq!(Node::on(&db).where_has("children", |q| q.where_("name", "twig")).get().await.unwrap()[0].name, "leaf");
    assert_eq!(Node::on(&db).doesnt_have("parent").count().await.unwrap(), 1);
}

// ---- the scenario ------------------------------------------------------------------

async fn scenario(db: Db) {
    // The hooks count for all databases together, so one at a time.
    static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _turn = TURN.lock().await;
    relations(db.clone()).await;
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
    assert!(created <= now() && created.for_humans() == "just now", "{d:?} timestamp: {created}");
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
        assert!(bob.roles().sync([editor.id.into(), Value::Null]).await.is_err());
        assert_eq!(bob.roles().get().await.unwrap().into_iter().map(|r| r.name).collect::<Vec<_>>(), ["writer"], "half a sync was kept");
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

    // Relations keep to the global scope of the related model.
    let readers = Reader::on(&db).with(&["posts", "roles"]).with_count(&["posts", "roles"]).order_by("id").get().await.unwrap();
    let reader = readers.iter().find(|r| r.id == ann.id).unwrap();
    assert_eq!(reader.posts.iter().map(|p| p.id).collect::<Vec<_>>(), [p1.id], "{d:?} the draft is hidden");
    assert_eq!(reader.roles.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["editor"]);
    assert_eq!((reader.posts_count, reader.roles_count), (Some(1), Some(1)));
    assert!(readers.iter().find(|r| r.id == bob.id).unwrap().roles.is_empty());
    let mut reader = Reader::on(&db).find(ann.id).await.unwrap();
    reader.load_on(&db, &["posts"]).await.unwrap();
    assert_eq!(reader.posts.len(), 1);
    assert_eq!(Reader::on(&db).where_has("posts", |q| q.where_("title", "Draft")).count().await.unwrap(), 0);
    assert_eq!(Reader::on(&db).has("roles").count().await.unwrap(), 1);
    let on_draft = Comment::on(&db).create(&json!({"commentable_type": "drafts", "commentable_id": p2.id, "body": "Hidden"})).await.unwrap();
    assert!(PostComment::on(&db).with(&["post"]).find(on_draft.id).await.unwrap().post.is_none());
    on_draft.force_delete_on(&db).await.unwrap();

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
    let queries = log.queries().all;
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

/// More values than one statement can bind, sums an `f64` can't hold, and
/// how the native date types read.
async fn big(db: Db) {
    let mut s = Schema::new(db.dialect());
    s.drop_if_exists("big_items");
    s.create("big_items", |t| {
        t.big_integer("id").unique();
        t.string("name").unique();
        t.uuid("code");
        t.decimal("price", 20, 2);
        t.date("day");
    });
    for q in s.statements() {
        db.execute(q, Vec::<Value>::new()).await.unwrap();
    }
    let items = || db.table("big_items");
    assert_eq!(items().sum::<i64>("id").await.unwrap(), 0);
    let name = |n: i64| format!("n{n} it's \\ \"ü\" ?");
    let code = |n: i64| format!("00000000-0000-4000-8000-{n:012}");
    let row = |n: i64| json!({ "id": n, "name": name(n), "code": code(n), "price": "10.25", "day": "2026-10-05" });
    let rows: Vec<_> = (1..=40_000).map(row).collect();
    assert_eq!(items().insert_many(&rows).await.unwrap(), 40_000);

    let late: Vec<_> = (50_001..=80_000).map(row).chain([row(1)]).collect();
    assert!(items().insert_many(&late).await.is_err());
    assert_eq!(items().count().await.unwrap(), 40_000, "a part of the failed rows was kept");
    assert_eq!(items().insert_or_ignore(&late[..20_000]).await.unwrap(), 20_000);
    assert_eq!(items().where_op("id", ">", 40_000).delete().await.unwrap(), 20_000);
    items().upsert(&rows, &["id"], &["day"]).await.unwrap();
    assert_eq!(items().count().await.unwrap(), 40_000);

    let found = |q: QueryBuilder| async move { q.where_op("id", ">", 1).count().await.unwrap() };
    assert_eq!(found(items().where_in("id", 1..=70_000_i64)).await, 39_999);
    assert_eq!(found(items().where_not_in("id", 3..=70_000_i64)).await, 1);
    assert_eq!(found(items().where_in("name", (1..=70_000).map(name))).await, 39_999);
    assert_eq!(found(items().where_not_in("name", (3..=70_000).map(name))).await, 1);
    assert_eq!(found(items().where_in("code", (1..=70_000).map(code))).await, 39_999);

    assert_eq!(items().sum::<f64>("price").await.unwrap(), 410_000.0);
    items().where_op("id", ">", 2).delete().await.unwrap();
    items().where_("id", 1).update(&json!({ "id": 9_007_199_254_740_993_i64 })).await.unwrap();
    assert_eq!(items().sum::<i64>("id").await.unwrap(), 9_007_199_254_740_995);
    if db.dialect() != Dialect::Sqlite {
        items().where_("id", 2).update(&json!({ "price": "123456789012345678.10" })).await.unwrap();
        assert_eq!(items().sum::<String>("price").await.unwrap(), "123456789012345688.35");
        let day: String = items().select(&["day"]).first().await.unwrap().unwrap();
        assert_eq!(day, "2026-10-05");
        let types = if db.dialect() == Dialect::Postgres { ["TIMESTAMPTZ '", "TIMESTAMP '", "TIME '"] } else { ["TIMESTAMP '", "TIMESTAMP '", "TIME '"] };
        for (sql, want) in [
            (format!("{}2026-01-02 03:04:05.120000'", types[1]), "2026-01-02T03:04:05.120"),
            (format!("{}2026-01-02 03:04:05'", types[1]), "2026-01-02T03:04:05"),
            (format!("{}03:04:05.000007'", types[2]), "03:04:05.000007"),
        ] {
            let got: Vec<String> = db.select(&format!("SELECT {sql}"), Vec::<Value>::new()).await.unwrap();
            assert_eq!(got, [want], "{sql}");
        }
        if db.dialect() == Dialect::Postgres {
            let got: Vec<String> = db.select(&format!("SELECT {}2026-01-02 03:04:05.5+05:45'", types[0]), Vec::<Value>::new()).await.unwrap();
            assert_eq!(got, ["2026-01-01T21:19:05.500Z"]);
        }
    }
    db.execute("DROP TABLE big_items", Vec::<Value>::new()).await.unwrap();
}

#[model(table = "shelves")]
struct Shelf {
    id: i64,
    code: Option<String>,
    #[has_many(foreign_key = "shelf_code", local_key = "code")]
    volumes: Vec<Volume>,
}

#[model]
struct Volume {
    id: i64,
    shelf_code: Option<String>,
    #[belongs_to(foreign_key = "shelf_code", owner_key = "code")]
    shelf: Option<Shelf>,
}

#[tokio::test]
async fn without_a_key_nothing_is_linked() {
    let db = Db::memory().await.unwrap();
    db.execute_script(
        "CREATE TABLE shelves (id INTEGER PRIMARY KEY, code TEXT); CREATE TABLE volumes (id INTEGER PRIMARY KEY, shelf_code TEXT);
         INSERT INTO shelves VALUES (1, NULL), (2, 'a'); INSERT INTO volumes VALUES (1, NULL), (2, 'a');",
    )
    .await
    .unwrap();
    db.scope(async {
        let (none, a) = (Shelf::find(1).await.unwrap(), Shelf::find(2).await.unwrap());
        assert_eq!(none.volumes().get().await.unwrap().len(), 0);
        assert_eq!(a.volumes().get().await.unwrap().len(), 1);
        let (none, a) = (Volume::find(1).await.unwrap(), Volume::find(2).await.unwrap());
        assert!(none.shelf().first().await.unwrap().is_none());
        assert_eq!(a.shelf().first().await.unwrap().unwrap().id, 2);
    })
    .await;
}

/// Columns with a foreign key, a unique value and an index can be added and dropped.
async fn changed_tables(db: Db) {
    let none = Vec::<Value>::new;
    let mut s = Schema::new(db.dialect());
    ["chy_migrations", "alter_cars", "alter_owners"].into_iter().for_each(|t| s.drop_if_exists(t));
    for q in s.statements() {
        db.execute(q, none()).await.unwrap();
    }
    let tables = Migrator::new().add(
        "1_tables",
        |s| {
            s.create("alter_owners", |t| {
                t.id();
            });
            s.create("alter_cars", |t| {
                t.id();
                t.foreign_id("first_owner_id").nullable().constrained_to("alter_owners");
            });
        },
        |_| {},
    );
    tables.run(&db).await.unwrap();
    db.execute("INSERT INTO alter_owners (id) VALUES (1)", none()).await.unwrap();
    db.execute("INSERT INTO alter_cars (id) VALUES (1)", none()).await.unwrap();
    let all = tables
        .add(
            "2_columns",
            |s| {
                s.alter("alter_cars", |t| {
                    t.foreign_id("owner_id").nullable().constrained_to("alter_owners").cascade_on_delete();
                    t.string("plate").nullable().unique();
                    t.string("color").default("red").index();
                })
            },
            |s| {
                s.alter("alter_cars", |t| {
                    t.drop_column("owner_id");
                    t.drop_column("plate");
                    t.drop_column("color");
                })
            },
        );
    let cars = || db.table("alter_cars");
    all.run(&db).await.unwrap();
    cars().insert(&json!({ "id": 2, "owner_id": 1, "plate": "A 1" })).await.unwrap();
    assert!(cars().insert(&json!({ "id": 3, "owner_id": 99 })).await.is_err(), "an unknown owner was accepted");
    assert!(cars().insert(&json!({ "id": 3, "plate": "A 1" })).await.is_err(), "the same plate was accepted twice");
    db.table("alter_owners").where_("id", 1).delete().await.unwrap();
    assert_eq!(cars().pluck::<i64>("id").await.unwrap(), [1], "the car of a deleted owner stayed");
    all.rollback_steps(&db, 1).await.unwrap();
    assert!(db.execute("SELECT color FROM alter_cars", none()).await.is_err(), "the column is still there");
    all.add("3_drop", |s| s.alter("alter_cars", |t| t.drop_column("first_owner_id")), |_| {}).run(&db).await.unwrap();
}

/// `chunk` keeps to the `limit` and `offset` of its query.
async fn pieces(db: Db) {
    let mut s = Schema::new(db.dialect());
    s.drop_if_exists("pieces");
    s.create("pieces", |t| {
        t.id();
    });
    for q in s.statements() {
        db.execute(q, Vec::<Value>::new()).await.unwrap();
    }
    let rows: Vec<_> = (1..=10).map(|id| json!({ "id": id })).collect();
    db.table("pieces").insert_many(&rows).await.unwrap();
    for (limit, offset, size, expected) in [(5, 2, 2, 3..=7), (4, 0, 4, 1..=4), (50, 7, 2, 8..=10), (3, 0, 100, 1..=3)] {
        let expected: Vec<i64> = expected.collect();
        let seen = std::sync::Mutex::new(Vec::new());
        let q = db.table("pieces").order_by("id").limit(limit).offset(offset);
        let total = q
            .chunk(size, |rows: Vec<Piece>| {
                seen.lock().unwrap().extend(rows.iter().map(|r| r.id));
                async { Ok(()) }
            })
            .await
            .unwrap();
        assert_eq!((total, &*seen.lock().unwrap()), (expected.len() as u64, &expected));
        seen.lock().unwrap().clear();
        db.scope(async {
            let q = Piece::query().limit(limit).offset(offset);
            q.chunk(size, |rows| {
                seen.lock().unwrap().extend(rows.iter().map(|r| r.id));
                async { Ok(()) }
            })
            .await
            .unwrap();
        })
        .await;
        assert_eq!(*seen.lock().unwrap(), expected);
    }
}

#[model]
struct Piece {
    id: i64,
}

async fn one_value(db: &Db, sql: &str) -> Option<String> {
    db.select_one::<Option<String>>(sql, Vec::<Value>::new()).await.unwrap().unwrap()
}

/// Exact numbers stay exact, whatever their size.
async fn long_numbers(db: &Db, ty: &str) {
    for n in ["0", "-0.5", "1.50", "10000", "-12345678.00010", "0.00001", "123456789012345678901234567890.123456789012345678901234567891"] {
        let decimals = n.split_once('.').map_or(0, |(_, d)| d.len());
        assert_eq!(one_value(db, &format!("SELECT CAST('{n}' AS {ty}(65, {decimals})) AS n")).await.as_deref(), Some(n));
    }
}

#[tokio::test]
async fn orm_on_sqlite() {
    let db = Db::memory().await.unwrap();
    big(db.clone()).await;
    changed_tables(db.clone()).await;
    pieces(db.clone()).await;
    scenario(db).await;
}

#[tokio::test]
async fn orm_on_postgres() {
    let Ok(url) = std::env::var("CHY_TEST_POSTGRES_URL") else {
        eprintln!("skipped: set CHY_TEST_POSTGRES_URL to run against PostgreSQL");
        return;
    };
    let db = Db::connect(&url).await.unwrap();
    long_numbers(&db, "NUMERIC").await;
    assert_eq!(one_value(&db, "SELECT 'NaN'::numeric AS n").await.as_deref(), Some("NaN"));
    assert_eq!(one_value(&db, "SELECT 1e40::numeric AS n").await, Some(format!("1{}", "0".repeat(40))));
    db.execute_script("DROP TABLE IF EXISTS moods; DROP TYPE IF EXISTS mood; CREATE TYPE mood AS ENUM ('sad', 'happy'); CREATE TABLE moods (now mood)")
        .await
        .unwrap();
    db.table("moods").insert(&json!({ "now": "happy" })).await.unwrap();
    assert_eq!(one_value(&db, "SELECT now FROM moods").await.as_deref(), Some("happy"));
    big(db.clone()).await;
    changed_tables(db.clone()).await;
    pieces(db.clone()).await;
    scenario(db).await;
}

#[tokio::test]
async fn orm_on_mysql() {
    let Ok(url) = std::env::var("CHY_TEST_MYSQL_URL") else {
        eprintln!("skipped: set CHY_TEST_MYSQL_URL to run against MySQL");
        return;
    };
    let db = Db::connect(&url).await.unwrap();
    long_numbers(&db, "DECIMAL").await;
    for time in ["08:30:00", "100:00:00", "-01:30:00"] {
        assert_eq!(one_value(&db, &format!("SELECT CAST('{time}' AS TIME) AS t")).await.as_deref(), Some(time));
    }
    big(db.clone()).await;
    changed_tables(db.clone()).await;
    pieces(db.clone()).await;
    scenario(db).await;
}
