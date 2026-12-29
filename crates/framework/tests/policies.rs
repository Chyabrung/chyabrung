//! `#[policy]`: checks on models, guests, `before`, input types and other types.

use chyabrung::prelude::*;
use chyabrung_testing::{test_db_with, TestClient};

#[model]
struct User {
    id: i64,
    name: String,
    admin: bool,
}

#[model]
struct Post {
    id: i64,
    user_id: i64,
    title: String,
    published: bool,
}

#[model]
struct Category {
    id: i64,
    open: bool,
}

struct PostPolicy;

#[policy]
impl PostPolicy {
    fn before(user: &User, ability: &str) -> Option<bool> {
        if user.name == "Banned" {
            return Some(false);
        }
        (user.admin && ability != "force_delete").then_some(true)
    }

    pub fn view(user: Option<&User>, post: &Post) -> bool {
        post.published || user.is_some_and(|u| u.id == post.user_id)
    }

    pub fn create(_: &User) -> bool {
        true
    }

    /// Only the author.
    pub fn update(user: &User, post: &Post) -> Access {
        if Self::owns(user, post) {
            Access::allow()
        } else {
            Access::deny("You do not own this post.")
        }
    }

    pub fn move_to(user: &User, post: &Post, category: &Category) -> bool {
        Self::owns(user, post) && category.open
    }

    pub fn label(_user: &User, _post: &Post, label: &str, max: usize) -> bool {
        label.len() <= max
    }

    pub async fn delete(user: &User, post: &Post) -> Result<Access> {
        if Post::query().where_("user_id", user.id).count().await? > 1 {
            return Ok(Self::update(user, post));
        }
        Ok(Access::deny("Keep at least one post."))
    }

    pub fn force_delete(_user: &User, _post: &Post) -> bool {
        false
    }

    pub fn secret(_user: &User, _post: &Post) -> Access {
        Access::deny_as_not_found()
    }

    pub fn paid(_user: &User) -> Access {
        Access::deny_with_status(402)
    }

    pub fn broken(_user: &User) -> Result<bool> {
        Err(Error::internal("the check failed"))
    }
}

impl PostPolicy {
    fn owns(user: &User, post: &Post) -> bool {
        user.id == post.user_id
    }
}

struct ReportPolicy;

#[policy]
impl ReportPolicy {
    pub fn view(user: &Identity) -> bool {
        user.has_permission("reports.view")
    }
}

struct Team {
    projects: u32,
    limit: u32,
}

impl Authorizable for Team {}

struct ProjectPolicy;

#[policy]
impl ProjectPolicy {
    pub fn create(team: &Team) -> bool {
        team.projects < team.limit
    }
}

async fn db() -> Db {
    let db = test_db_with(&Migrator::new()).await;
    db.execute_script(
        "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL, admin BOOLEAN NOT NULL);
         CREATE TABLE posts (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL, title TEXT NOT NULL, published BOOLEAN NOT NULL);
         CREATE TABLE categories (id INTEGER PRIMARY KEY, open BOOLEAN NOT NULL);
         INSERT INTO users VALUES (1, 'Ann', FALSE), (2, 'Bob', FALSE), (3, 'Root', TRUE), (4, 'Banned', TRUE);
         INSERT INTO posts VALUES (1, 1, 'Hello', TRUE), (2, 1, 'Draft', FALSE), (3, 2, 'Only', FALSE);
         INSERT INTO categories VALUES (1, TRUE), (2, FALSE);",
    )
    .await
    .unwrap();
    db
}

fn user(id: i64, name: &str, admin: bool) -> User {
    User { id, name: name.into(), admin }
}

fn post(id: i64, user_id: i64) -> Post {
    Post { id, user_id, title: "x".into(), published: false }
}

fn status(r: Result<()>) -> u16 {
    r.map_or_else(|e| e.status().as_u16(), |_| 200)
}

#[chyabrung::test]
async fn answers_and_denials() {
    let (ann, bob) = (user(1, "Ann", false), user(2, "Bob", false));
    let hers = post(1, 1);
    ann.authorize(PostPolicy::update, &hers).await.unwrap();
    let err = bob.authorize(PostPolicy::update, &hers).await.unwrap_err();
    assert_eq!((err.status().as_u16(), err.message()), (403, "You do not own this post."));
    assert!(!bob.can(PostPolicy::update, &hers).await.unwrap());
    assert!(ann.can(PostPolicy::create, ()).await.unwrap());

    let open = Category { id: 1, open: true };
    let closed = Category { id: 2, open: false };
    assert!(ann.can(PostPolicy::move_to, (&hers, &open)).await.unwrap());
    let err = ann.authorize(PostPolicy::move_to, (&hers, &closed)).await.unwrap_err();
    assert_eq!(err.message(), "This action is unauthorized.");
    let label = String::from("news");
    assert!(ann.can(PostPolicy::label, (&hers, &label, 4)).await.unwrap());
    assert!(!ann.can(PostPolicy::label, (&hers, "too long", 4)).await.unwrap());

    assert_eq!(status(ann.authorize(PostPolicy::secret, &hers).await), 404);
    assert_eq!(status(ann.authorize(PostPolicy::paid, ()).await), 402);
    assert_eq!(status(ann.authorize(PostPolicy::broken, ()).await), 500);
    assert!(ann.can(PostPolicy::broken, ()).await.is_err(), "a failed check is not a denial");
    assert_eq!(status(Access::deny_with_status(200).into_result()), 403, "a denial is always an error");
}

#[chyabrung::test]
async fn before_runs_first() {
    let (root, banned) = (user(3, "Root", true), user(4, "Banned", true));
    let other = post(1, 1);
    assert!(root.can(PostPolicy::update, &other).await.unwrap());
    assert!(root.can(PostPolicy::delete, &other).await.unwrap(), "async abilities too");
    assert!(!root.can(PostPolicy::force_delete, &other).await.unwrap());
    assert!(!banned.can(PostPolicy::create, ()).await.unwrap());
}

#[chyabrung::test]
async fn policies_are_plain_functions_in_tests() {
    let (ann, root) = (user(1, "Ann", false), user(3, "Root", true));
    assert!(PostPolicy::update(&ann, &post(1, 1)).is_allowed());
    assert!(!PostPolicy::update(&ann, &post(1, 2)).is_allowed());
    assert!(PostPolicy::update(&root, &post(1, 2)).is_allowed(), "`before` runs here too");
    assert!(!PostPolicy::view(None, &post(1, 2)));
    assert!(PostPolicy::view(Some(&root), &post(1, 2)));
}

#[chyabrung::test]
async fn other_types() {
    assert!(Team { projects: 1, limit: 2 }.can(ProjectPolicy::create, ()).await.unwrap());
    assert_eq!(status(Team { projects: 2, limit: 2 }.authorize(ProjectPolicy::create, ()).await), 403);
}

#[chyabrung::test]
async fn async_checks_use_the_database() {
    db().await
        .scope(async {
            let (ann, bob) = (User::find(1).await.unwrap(), User::find(2).await.unwrap());
            assert!(ann.can(PostPolicy::delete, &Post::find(1).await.unwrap()).await.unwrap());
            let err = bob.authorize(PostPolicy::delete, &Post::find(3).await.unwrap()).await.unwrap_err();
            assert_eq!(err.message(), "Keep at least one post.");
        })
        .await;
}

async fn show(user: Option<Auth<User>>, post: Post) -> Result<Post> {
    user.authorize(PostPolicy::view, &post).await?;
    Ok(post)
}

async fn flags(user: Option<Auth<User>>, post: Post) -> Result<Json<serde_json::Value>> {
    Ok(Json(json!({ "view": user.can(PostPolicy::view, &post).await?, "update": user.can(PostPolicy::update, &post).await? })))
}

async fn destroy(user: Auth<User>, post: Post) -> Result<NoContent> {
    user.authorize(PostPolicy::delete, &post).await?;
    Ok(NoContent)
}

async fn reports(user: Auth) -> Result<&'static str> {
    user.authorize(ReportPolicy::view, ()).await?;
    Ok("reports")
}

async fn raw(req: Request) -> Result<&'static str> {
    req.authorize(PostPolicy::create, ()).await?;
    Ok("raw")
}

async fn members_only(req: Request, next: Next) -> Response {
    match req.authorize(PostPolicy::create, ()).await {
        Ok(()) => next(req).await,
        Err(e) => e.into_response(),
    }
}

#[derive(Deserialize, Validate)]
#[validate(authorize(PostPolicy::update, route("post")))]
struct UpdatePost {
    #[validate(required)]
    title: String,
}

async fn update(input: UpdatePost) -> String {
    input.title
}

#[derive(Deserialize, Validate)]
#[validate(authorize(PostPolicy::move_to, route, route("destination")))]
struct MovePost {
    note: String,
}

async fn move_post(input: MovePost) -> String {
    input.note
}

#[derive(Deserialize, Validate)]
#[validate(authorize(PostPolicy::create))]
struct NewPost {
    #[validate(required)]
    title: String,
}

async fn store(input: NewPost) -> String {
    input.title
}

async fn client() -> TestClient {
    TestClient::new(App::bare().state(db().await).routes(|route| {
        route.get("/posts/{post}", show);
        route.get("/posts/{post}/flags", flags);
        route.delete("/posts/{post}", destroy);
        route.put("/posts/{post}", update);
        route.post("/posts/{post}/move/{destination}", move_post);
        route.post("/posts", store);
        route.get("/reports", reports);
        route.get("/raw", raw);
        route.get("/members", || async { "in" }).middleware(members_only);
    }))
}

fn id(n: &str) -> Identity {
    Identity::new(n)
}

#[chyabrung::test]
async fn handlers() {
    let c = client().await;
    c.get("/posts/1").send().await.assert_ok();
    c.get("/posts/2").send().await.assert_forbidden();
    c.get("/posts/2").acting_as(id("1")).send().await.assert_ok();
    c.get("/posts/2").acting_as(id("2")).send().await.assert_forbidden();
    c.get("/posts/1/flags").send().await.assert_json(json!({ "view": true, "update": false }));

    c.delete("/posts/1").send().await.assert_unauthorized();
    c.delete("/posts/1").acting_as(id("1")).send().await.assert_status(204);
    c.delete("/posts/3")
        .acting_as(id("2"))
        .send()
        .await
        .assert_forbidden()
        .assert_json_path("error.message", "Keep at least one post.");
    c.delete("/posts/1").acting_as(id("99")).send().await.assert_unauthorized();
    c.delete("/posts/1").acting_as(id("1abc")).send().await.assert_unauthorized();

    c.get("/reports").acting_as(id("1")).send().await.assert_forbidden();
    c.get("/reports").acting_as(id("1").with_permission("reports.*")).send().await.assert_ok();
}

#[chyabrung::test]
async fn requests_and_middleware() {
    let c = client().await;
    for path in ["/raw", "/members"] {
        c.get(path).send().await.assert_forbidden();
        c.get(path).acting_as(id("4")).send().await.assert_forbidden();
        c.get(path).acting_as(id("1")).send().await.assert_ok();
    }
}

#[chyabrung::test]
async fn input_types_authorize_before_validating() {
    let c = client().await;
    let empty = json!({ "title": "" });
    c.put("/posts/1").json(&empty).send().await.assert_forbidden();
    c.put("/posts/1").acting_as(id("2")).json(&empty).send().await.assert_forbidden();
    c.put("/posts/1").acting_as(id("1")).json(&empty).send().await.assert_invalid("title");
    c.put("/posts/1").acting_as(id("1")).json(&json!({ "title": "New" })).send().await.assert_ok().assert_see("New");
    c.put("/posts/77").acting_as(id("1")).json(&empty).send().await.assert_not_found();
    c.put("/posts/abc").acting_as(id("1")).json(&empty).send().await.assert_not_found();

    let note = json!({ "note": "moved" });
    c.post("/posts/1/move/1").acting_as(id("1")).json(&note).send().await.assert_ok();
    c.post("/posts/1/move/2").acting_as(id("1")).json(&note).send().await.assert_forbidden();
    c.post("/posts").json(&empty).send().await.assert_forbidden();
    c.post("/posts").acting_as(id("1")).json(&json!({ "title": "Hi" })).send().await.assert_ok();
}
