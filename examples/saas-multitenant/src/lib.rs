//! A multi-tenant SaaS backend.
//!
//! - `POST http://example.test/signup` creates a tenant + owner and queues a welcome email.
//! - `POST http://acme.example.test/login` logs in (session cookie scoped to the tenant).
//! - `GET|POST http://acme.example.test/projects` — data isolated per tenant.
//! - `DELETE /projects/:id` needs the `projects.delete` permission (owner/admin).
//! - `GET /members` is owner-only.

use chyabrung::db::Migration;
use chyabrung::jobs::{Job, JobContext, Queue, Scheduler, Worker};
use chyabrung::mail::{Mail, Mailer, Templates};
use chyabrung::prelude::*;
use chyabrung::tenancy::{tenancy, DbResolver, Tenant, TenantDb};
use std::time::Duration;

/// Base domain for tenant subdomains.
pub const BASE_DOMAIN: &str = "example.test";

// ---- schema ---------------------------------------------------------------

struct Init;
impl Migration for Init {
    fn name(&self) -> &str {
        "20240101000000_init"
    }
    fn up(&self, s: &mut Schema) {
        s.create("tenants", |t| {
            t.id();
            t.string_len("slug", 63).unique();
            t.string("name");
            t.timestamps();
        });
        s.create("users", |t| {
            t.id();
            t.string("tenant_id").index();
            t.string("name");
            t.string("email");
            t.string("password_hash");
            t.string_len("role", 20).default("member");
            t.timestamps();
            t.unique_on(&["tenant_id", "email"]);
        });
        s.create("projects", |t| {
            t.id();
            t.string("tenant_id").index();
            t.string("name");
            t.timestamps();
        });
    }
    fn down(&self, s: &mut Schema) {
        s.drop("projects");
        s.drop("users");
        s.drop("tenants");
    }
}

/// Migrations.
pub fn migrator() -> Migrator {
    Migrator::new().add(Init)
}

// ---- jobs ------------------------------------------------------------------

/// Sends the welcome email after signup.
#[derive(Debug, Serialize, Deserialize)]
pub struct SendWelcomeEmail {
    pub email: String,
    pub name: String,
    pub tenant: String,
}

#[async_trait]
impl Job for SendWelcomeEmail {
    const NAME: &'static str = "send_welcome_email";
    async fn handle(&self, ctx: &JobContext) -> Result<()> {
        let mailer: Mailer = ctx.state()?;
        let templates: Templates = ctx.state()?;
        let mail = Mail::new().to(self.email.clone()).template(
            &templates,
            "welcome",
            json!({ "name": self.name, "url": format!("https://{}.{BASE_DOMAIN}", self.tenant) }),
        )?;
        mailer.send(mail).await
    }
}

/// Mail templates.
pub fn templates() -> Templates {
    Templates::new().add(
        "welcome",
        "Welcome to Chyabrung SaaS, {{ name }}!",
        "<h1>Hi {{ name }} 🥁</h1><p>Your workspace is ready at <a href=\"{{ url }}\">{{ url }}</a>.</p>",
    )
}

/// A worker that processes this app's jobs.
pub fn worker(queue: Queue, mailer: Mailer) -> Worker {
    Worker::new(queue).register::<SendWelcomeEmail>().state(mailer).state(templates())
}

/// Periodic maintenance.
pub fn scheduler(db: Db) -> Scheduler {
    Scheduler::new().every(Duration::from_secs(3600), "report", move || {
        let db = db.clone();
        async move {
            let n = db.table("tenants").count().await?;
            tracing::info!("hourly report: {n} tenants");
            Ok(())
        }
    })
}

// ---- inputs ------------------------------------------------------------------

#[derive(Deserialize, Validate)]
struct Signup {
    #[validate(required, min = 3, max = 30, regex = "^[a-z0-9-]+$", message = "Use 3-30 lowercase letters, digits or dashes.")]
    workspace: String,
    #[validate(required)]
    company: String,
    #[validate(required)]
    name: String,
    #[validate(required, email)]
    email: String,
    #[validate(required, min = 8)]
    password: String,
}

#[derive(Deserialize, Validate)]
struct Login {
    #[validate(required, email)]
    email: String,
    #[validate(required)]
    password: String,
}

#[derive(Deserialize, Validate)]
struct NewProject {
    #[validate(required, max = 100)]
    name: String,
}

#[derive(Deserialize, Validate)]
struct Invite {
    #[validate(required)]
    name: String,
    #[validate(required, email)]
    email: String,
    #[validate(required, min = 8)]
    password: String,
    role: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Member {
    id: i64,
    name: String,
    email: String,
    role: String,
}

// ---- handlers ------------------------------------------------------------------

async fn signup(State(db): State<Db>, State(queue): State<Queue>, Valid(Json(s)): Valid<Json<Signup>>) -> Result<(StatusCode, Json<serde_json::Value>)> {
    if ["www", "app", "api", "admin"].contains(&s.workspace.as_str()) {
        return Err(Error::unprocessable("This workspace name is reserved."));
    }
    let hash = password::hash_async(s.password).await?;
    let email = s.email.to_lowercase();
    let (slug, name) = (s.workspace.clone(), s.name.clone());
    let tenant_id = db
        .transaction(|tx| async move {
            let tid = tx.table("tenants").insert_get_id(&json!({ "slug": s.workspace, "name": s.company })).await?;
            tx.table("users")
                .insert(&json!({ "tenant_id": tid.to_string(), "name": s.name, "email": email, "password_hash": hash, "role": "owner" }))
                .await?;
            Ok(tid)
        })
        .await?;
    queue.dispatch(SendWelcomeEmail { email: s.email, name, tenant: slug.clone() }).await?;
    Ok((StatusCode::CREATED, Json(json!({ "tenant_id": tenant_id, "url": format!("https://{slug}.{BASE_DOMAIN}") }))))
}

fn permissions_for(role: &str) -> &'static [&'static str] {
    match role {
        "owner" => &["*"],
        "admin" => &["projects.*", "members.view"],
        _ => &["projects.view", "projects.create"],
    }
}

async fn login(tenant: Tenant, State(db): State<Db>, session: Session, Valid(Json(l)): Valid<Json<Login>>) -> Result<Json<serde_json::Value>> {
    #[derive(Deserialize)]
    struct Row {
        id: i64,
        name: String,
        password_hash: String,
        role: String,
    }
    let row: Option<Row> = db.table("users").where_("tenant_id", tenant.id.clone()).where_("email", l.email.to_lowercase()).first().await?;
    let invalid = || Error::unauthorized("Invalid email or password.");
    let row = row.ok_or_else(invalid)?;
    if !password::verify_async(l.password, row.password_hash).await {
        return Err(invalid());
    }
    let mut id = Identity::new(row.id.to_string()).with_name(row.name).with_role(row.role.clone()).with_tenant(tenant.slug.clone());
    for p in permissions_for(&row.role) {
        id = id.with_permission(*p);
    }
    session.login(&id)?;
    Ok(Json(json!({ "ok": true, "role": row.role })))
}

async fn logout(session: Session) -> StatusCode {
    session.logout();
    StatusCode::NO_CONTENT
}

async fn me(Auth(id): Auth, tenant: Tenant) -> Json<serde_json::Value> {
    Json(json!({ "id": id.id, "name": id.name, "roles": id.roles, "tenant": tenant.name }))
}

async fn list_projects(Auth(id): Auth, db: TenantDb) -> Result<Json<Vec<serde_json::Value>>> {
    id.authorize("projects.view")?;
    Ok(Json(db.table("projects").select(&["id", "name"]).order_by("id").get().await?))
}

async fn create_project(Auth(id): Auth, db: TenantDb, Valid(Json(p)): Valid<Json<NewProject>>) -> Result<(StatusCode, Json<serde_json::Value>)> {
    id.authorize("projects.create")?;
    let pid = db.insert("projects", &json!({ "name": p.name, "created_at": chyabrung::db::model::now() })).await?;
    Ok((StatusCode::CREATED, Json(json!({ "id": pid, "name": p.name }))))
}

async fn delete_project(Auth(id): Auth, db: TenantDb, Path(pid): Path<i64>) -> Result<StatusCode> {
    id.authorize("projects.delete")?;
    match db.table("projects").where_("id", pid).delete().await? {
        0 => Err(Error::not_found("Project not found")),
        _ => Ok(StatusCode::NO_CONTENT),
    }
}

async fn members(db: TenantDb) -> Result<Json<Vec<Member>>> {
    Ok(Json(db.table("users").select(&["id", "name", "email", "role"]).order_by("id").get().await?))
}

async fn invite(Auth(id): Auth, db: TenantDb, Valid(Json(i)): Valid<Json<Invite>>) -> Result<StatusCode> {
    id.authorize("members.invite")?;
    let role = i.role.unwrap_or_else(|| "member".into());
    if !["admin", "member"].contains(&role.as_str()) {
        return Err(Error::unprocessable("role must be admin or member"));
    }
    let hash = password::hash_async(i.password).await?;
    db.insert("users", &json!({ "name": i.name, "email": i.email.to_lowercase(), "password_hash": hash, "role": role })).await?;
    Ok(StatusCode::CREATED)
}

/// Requests on a tenant subdomain only, and sessions must belong to that tenant.
async fn tenant_guard(req: Request, next: Next) -> Response {
    let Some(tenant) = req.extensions().get::<Tenant>().cloned() else {
        return Error::not_found("Open this on your workspace subdomain").into_response();
    };
    if let Some(id) = req.extensions().get::<Identity>() {
        if id.tenant.as_deref() != Some(tenant.slug.as_str()) {
            return Error::forbidden("This session belongs to another workspace").into_response();
        }
    }
    next(req).await
}

/// Build the app.
pub fn app(db: Db, queue: Queue, key: Key) -> App {
    App::new()
        .state(db.clone())
        .state(queue)
        .middleware(request_id())
        .middleware(logger())
        .middleware(secure_headers())
        .middleware(tenancy(BASE_DOMAIN, DbResolver::new(db)).optional().header("x-tenant"))
        .middleware(sessions(key))
        .get("/", |t: Option<Tenant>| async move {
            match t {
                Some(t) => Json(json!({ "workspace": t.name })),
                None => Json(json!({ "product": "Chyabrung SaaS", "signup": "POST /signup" })),
            }
        })
        .post("/signup", signup)
        .group("/", |r| {
            r.middleware(tenant_guard)
                .post("/login", login)
                .post("/logout", logout)
                .group("/", |r| {
                    r.middleware(require_auth())
                        .get("/me", me)
                        .get("/projects", list_projects)
                        .post("/projects", create_project)
                        .delete("/projects/:id", delete_project)
                        .post("/members", invite)
                        .group("/members", |r| r.middleware(require_role("owner")).get("/", members))
                })
        })
}
