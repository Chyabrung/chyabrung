//! A JSON REST API built with Chyabrung.
//!
//! - `POST /api/auth/register`, `POST /api/auth/login` → JWT
//! - `GET /api/me`
//! - `GET|POST /api/posts`, `GET|PUT|DELETE /api/posts/{id}`
//! - `GET /api/stats` (cached), `POST /api/upload` (multipart)
//! - `GET /api/events` (Server-Sent Events), `GET /ws` (WebSocket echo)

use chyabrung::prelude::*;
use chyabrung::storage::Storage;
use chyabrung::ws::Message;
use std::time::Duration;

// ---- models -------------------------------------------------------------------

/// A user. The password hash is never serialized to clients.
#[model]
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
#[model]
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

/// All migrations of this app: the files in `migrations/`.
pub fn migrator() -> Migrator {
    chyabrung::db::migrations!()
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

#[derive(Debug, Deserialize, Validate)]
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

async fn register(jwt: Jwt, input: Register) -> Result<Created<TokenResponse>> {
    let hash = password::hash_async(input.password).await?;
    let user = User::create(
        &json!({ "name": input.name, "email": input.email.to_lowercase(), "password_hash": hash, "role": "user" }),
    )
    .await?;
    let token = jwt.issue(&identity_for(&user))?;
    Ok(Created(TokenResponse { token, user }))
}

async fn login(jwt: Jwt, input: Login) -> Result<Json<TokenResponse>> {
    let user: Option<User> = User::query().where_("email", input.email.to_lowercase()).first().await?;
    let invalid = || Error::unauthorized("These credentials do not match our records.");
    // Same response time whether or not the email exists.
    if !password::check_async(input.password, user.as_ref().map(|u| u.password_hash.clone())).await {
        return Err(invalid());
    }
    let user = user.ok_or_else(invalid)?;
    Ok(Json(TokenResponse { token: jwt.issue(&identity_for(&user))?, user }))
}

async fn me(user: Auth) -> Result<User> {
    User::find(user.id.parse::<i64>().unwrap_or_default()).await
}

async fn list_posts(paging: Paging) -> Result<Page<Post>> {
    Post::query().where_("published", true).latest().paginate(paging.page.unwrap_or(1), paging.per_page.unwrap_or(10)).await
}

async fn create_post(user: Auth, input: PostInput) -> Result<Created<Post>> {
    let post = Post::create(
        &json!({ "user_id": user.id.parse::<i64>().unwrap_or_default(), "title": input.title, "body": input.body, "published": input.published }),
    )
    .await?;
    Cache::forget("stats").await?;
    Ok(Created(post))
}

async fn show_post(post: Post) -> Post {
    post
}

/// Who may change a post: its author, or someone with the permission.
struct PostPolicy;

#[policy]
impl PostPolicy {
    pub fn update(user: &Identity, post: &Post) -> Access {
        Self::owner_or(user, post, "posts.update")
    }
    pub fn delete(user: &Identity, post: &Post) -> Access {
        Self::owner_or(user, post, "posts.delete")
    }
}

impl PostPolicy {
    fn owner_or(user: &Identity, post: &Post, permission: &str) -> Access {
        if user.id == post.user_id.to_string() || user.has_permission(permission) {
            Access::allow()
        } else {
            Access::deny("You can only change your own posts.")
        }
    }
}

async fn update_post(user: Auth, mut post: Post, input: PostInput) -> Result<Post> {
    user.authorize(PostPolicy::update, &post).await?;
    post.title = input.title;
    post.body = input.body;
    post.published = input.published;
    post.save().await?;
    post.refresh().await
}

async fn delete_post(user: Auth, post: Post) -> Result<NoContent> {
    user.authorize(PostPolicy::delete, &post).await?;
    post.delete().await?;
    Cache::forget("stats").await?;
    Ok(NoContent)
}

async fn stats() -> Result<Json<serde_json::Value>> {
    let v = Cache::remember("stats", 1.minutes(), || async {
        Ok(json!({ "users": User::query().count().await?, "posts": Post::query().count().await? }))
    })
    .await?;
    Ok(Json(v))
}

async fn upload(_user: Auth, storage: Storage, mut form: Multipart) -> Result<Json<serde_json::Value>> {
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

/// Every URL of the app.
fn routes(route: &mut Route) {
    route.get("/", || async { Json(json!({ "name": "rest-api", "framework": "chyabrung 🥁" })) });
    route.get("/ws", ws);
    route.prefix("/api").group(|route| {
        route.prefix("/auth").middleware(rate_limit(20, Duration::from_secs(60))).group(|route| {
            route.post("/register", register);
            route.post("/login", login);
        });
        route.get("/me", me);
        route.get("/posts", list_posts);
        route.post("/posts", create_post);
        route.get("/posts/{id}", show_post).name("posts.show");
        route.put("/posts/{id}", update_post);
        route.delete("/posts/{id}", delete_post);
        route.get("/stats", stats);
        route.post("/upload", upload);
        route.get("/events", events);
    });
}

/// Build the application.
pub fn app(db: Db, jwt: Jwt, storage: Storage) -> App {
    let roles = Roles::new().role("admin", &["*"]).role("editor", &["posts.update"]).role("user", &[]);
    App::new()
        .state(db)
        .state(jwt.clone())
        .state(storage)
        .state(roles)
        .middleware(request_id())
        .middleware(logger())
        .middleware(secure_headers())
        .middleware(cors())
        .middleware(compression())
        .middleware(timeout(Duration::from_secs(30)))
        .middleware(authenticate().jwt(jwt))
        .routes(routes)
        .static_files("/storage", "storage/public")
        .body_limit(10 * 1024 * 1024)
}
