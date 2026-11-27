//! A JSON REST API built with Chyabrung.
//!
//! - `POST /api/auth/register`, `POST /api/auth/login` → JWT
//! - `GET /api/me`
//! - `GET|POST /api/posts`, `GET|PUT|DELETE /api/posts/:id`
//! - `GET /api/stats` (cached), `POST /api/upload` (multipart)
//! - `GET /api/events` (Server-Sent Events), `GET /ws` (WebSocket echo)

use chyabrung::db::Migration;
use chyabrung::prelude::*;
use chyabrung::storage::Storage;
use chyabrung::ws::Message;
use std::time::Duration;

// ---- models -------------------------------------------------------------------

/// A user. The password hash is never serialized to clients.
#[derive(Debug, Clone, Serialize, Deserialize, Model)]
#[model(timestamps)]
pub struct User {
    pub id: i64,
    pub name: String,
    pub email: String,
    #[serde(skip_serializing, default)]
    pub password_hash: String,
    pub role: String,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

/// A blog post.
#[derive(Debug, Clone, Serialize, Deserialize, Model)]
#[model(timestamps)]
pub struct Post {
    pub id: i64,
    pub user_id: i64,
    pub title: String,
    pub body: String,
    pub published: bool,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

// ---- migrations ----------------------------------------------------------------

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
            t.string("password_hash");
            t.string_len("role", 20).default("user");
            t.timestamps();
        });
    }
    fn down(&self, s: &mut Schema) {
        s.drop("users");
    }
}

struct CreatePosts;
impl Migration for CreatePosts {
    fn name(&self) -> &str {
        "20240101000001_create_posts"
    }
    fn up(&self, s: &mut Schema) {
        s.create("posts", |t| {
            t.id();
            t.foreign_id("user_id").references("users", "id").on_delete("cascade").index();
            t.string("title");
            t.text("body");
            t.boolean("published").default(false);
            t.timestamps();
        });
    }
    fn down(&self, s: &mut Schema) {
        s.drop("posts");
    }
}

/// All migrations of this app.
pub fn migrator() -> Migrator {
    Migrator::new().add(CreateUsers).add(CreatePosts)
}

// ---- input types -----------------------------------------------------------------

#[derive(Debug, Deserialize, Validate)]
struct Register {
    #[validate(required, min = 2, max = 60)]
    name: String,
    #[validate(required, email)]
    email: String,
    #[validate(required, min = 8, message = "Passwords need at least 8 characters.")]
    password: String,
}

#[derive(Debug, Deserialize, Validate)]
struct Login {
    #[validate(required, email)]
    email: String,
    #[validate(required)]
    password: String,
}

#[derive(Debug, Deserialize, Serialize, Validate)]
struct PostInput {
    #[validate(required, min = 3, max = 200)]
    title: String,
    #[validate(required)]
    body: String,
    #[serde(default)]
    published: bool,
}

#[derive(Debug, Deserialize)]
struct Paging {
    page: Option<u64>,
    per_page: Option<u64>,
}

#[derive(Serialize)]
struct TokenResponse {
    token: String,
    user: User,
}

fn identity_for(u: &User) -> Identity {
    Identity::new(u.id.to_string()).with_name(u.name.clone()).with_role(u.role.clone())
}

// ---- handlers ----------------------------------------------------------------------

async fn register(
    State(db): State<Db>,
    State(jwt): State<Jwt>,
    Valid(Json(input)): Valid<Json<Register>>,
) -> Result<(StatusCode, Json<TokenResponse>)> {
    let hash = password::hash_async(input.password).await?;
    let user = User::create(
        &db,
        &json!({ "name": input.name, "email": input.email.to_lowercase(), "password_hash": hash, "role": "user" }),
    )
    .await?;
    let token = jwt.issue(&identity_for(&user))?;
    Ok((StatusCode::CREATED, Json(TokenResponse { token, user })))
}

async fn login(State(db): State<Db>, State(jwt): State<Jwt>, Valid(Json(input)): Valid<Json<Login>>) -> Result<Json<TokenResponse>> {
    let user: Option<User> = User::query(&db).where_("email", input.email.to_lowercase()).first().await?;
    let invalid = || Error::unauthorized("These credentials do not match our records.");
    let user = user.ok_or_else(invalid)?;
    if !password::verify_async(input.password, user.password_hash.clone()).await {
        return Err(invalid());
    }
    Ok(Json(TokenResponse { token: jwt.issue(&identity_for(&user))?, user }))
}

async fn me(Auth(id): Auth, State(db): State<Db>) -> Result<Json<User>> {
    Ok(Json(User::find(&db, id.id.parse::<i64>().unwrap_or_default()).await?))
}

async fn list_posts(State(db): State<Db>, Query(p): Query<Paging>) -> Result<Json<Page<Post>>> {
    let page = Post::query(&db).where_("published", true).latest().paginate(p.page.unwrap_or(1), p.per_page.unwrap_or(10)).await?;
    Ok(Json(page))
}

async fn create_post(Auth(id): Auth, State(db): State<Db>, State(cache): State<Cache>, Valid(Json(input)): Valid<Json<PostInput>>) -> Result<(StatusCode, Json<Post>)> {
    let post = Post::create(
        &db,
        &json!({ "user_id": id.id.parse::<i64>().unwrap_or_default(), "title": input.title, "body": input.body, "published": input.published }),
    )
    .await?;
    cache.forget("stats").await?;
    Ok((StatusCode::CREATED, Json(post)))
}

async fn show_post(State(db): State<Db>, Path(id): Path<i64>) -> Result<Json<Post>> {
    Ok(Json(Post::find(&db, id).await?))
}

fn ensure_owner(id: &Identity, post: &Post, permission: &str) -> Result<()> {
    if id.id == post.user_id.to_string() || id.can(permission) {
        Ok(())
    } else {
        Err(Error::forbidden("You can only change your own posts."))
    }
}

async fn update_post(Auth(id): Auth, State(db): State<Db>, Path(pid): Path<i64>, Valid(Json(input)): Valid<Json<PostInput>>) -> Result<Json<Post>> {
    let mut post = Post::find(&db, pid).await?;
    ensure_owner(&id, &post, "posts.update")?;
    post.title = input.title;
    post.body = input.body;
    post.published = input.published;
    post.save(&db).await?;
    Ok(Json(post.refresh(&db).await?))
}

async fn delete_post(Auth(id): Auth, State(db): State<Db>, State(cache): State<Cache>, Path(pid): Path<i64>) -> Result<StatusCode> {
    let post = Post::find(&db, pid).await?;
    ensure_owner(&id, &post, "posts.delete")?;
    post.delete(&db).await?;
    cache.forget("stats").await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn stats(State(db): State<Db>, State(cache): State<Cache>) -> Result<Json<serde_json::Value>> {
    let v = cache
        .remember("stats", Some(Duration::from_secs(60)), || async {
            Ok(json!({ "users": User::query(&db).count().await?, "posts": Post::query(&db).count().await? }))
        })
        .await?;
    Ok(Json(v))
}

async fn upload(Auth(_): Auth, State(storage): State<Storage>, mut form: Multipart) -> Result<Json<serde_json::Value>> {
    while let Some(field) = form.next_field().await? {
        if let Some(name) = field.file_name().map(str::to_owned) {
            let ext = std::path::Path::new(&name).extension().and_then(|e| e.to_str()).unwrap_or("bin").to_string();
            let key = format!("uploads/{}.{ext}", chyabrung::auth::random_token(12));
            storage.put(&key, field.bytes().await?).await?;
            return Ok(Json(json!({ "path": key, "url": storage.url(&key) })));
        }
    }
    Err(Error::bad_request("Send a file in a multipart field"))
}

async fn events() -> Sse {
    let stream = futures_util::stream::unfold(0u32, |n| async move {
        tokio::time::sleep(Duration::from_secs(1)).await;
        Some((Event::default().event("tick").id(n.to_string()).data(format!("{{\"n\":{n}}}")), n + 1))
    });
    Sse::new(stream).keep_alive(Duration::from_secs(15))
}

async fn ws(ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(|mut socket| async move {
        let _ = socket.send_text("welcome to chyabrung").await;
        while let Some(Ok(msg)) = socket.recv().await {
            match msg {
                Message::Text(t) => {
                    if socket.send_text(format!("echo: {t}")).await.is_err() {
                        break;
                    }
                }
                Message::Close(_) => break,
                _ => {}
            }
        }
    })
}

// ---- app -------------------------------------------------------------------------

/// Build the application.
pub fn app(db: Db, jwt: Jwt, cache: Cache, storage: Storage) -> App {
    let roles = Roles::new().role("admin", &["*"]).role("editor", &["posts.update"]).role("user", &[]);
    App::new()
        .state(db)
        .state(jwt.clone())
        .state(cache)
        .state(storage)
        .state(roles)
        .middleware(request_id())
        .middleware(logger())
        .middleware(secure_headers())
        .middleware(cors())
        .middleware(compression())
        .middleware(timeout(Duration::from_secs(30)))
        .middleware(authenticate().jwt(jwt))
        .get("/", || async { Json(json!({ "name": "rest-api", "framework": "chyabrung 🥁" })) })
        .get("/ws", ws)
        .group("/api", |r| {
            r.group("/auth", |r| {
                r.middleware(rate_limit(20, Duration::from_secs(60)))
                    .post("/register", register)
                    .post("/login", login)
            })
            .get("/me", me)
            .get("/posts", list_posts)
            .post("/posts", create_post)
            .get("/posts/:id", show_post)
            .name("posts.show")
            .put("/posts/:id", update_post)
            .delete("/posts/:id", delete_post)
            .get("/stats", stats)
            .post("/upload", upload)
            .get("/events", events)
        })
        .static_files("/storage", "storage/public")
        .body_limit(10 * 1024 * 1024)
}
