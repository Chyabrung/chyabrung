//! A multi-tenant SaaS backend.
//!
//! - `POST http://example.test/api/signup` creates a tenant + owner and queues a welcome email.
//! - `POST http://acme.example.test/api/login` logs in (session cookie scoped to the tenant).
//! - `GET|POST http://acme.example.test/api/projects` — data isolated per tenant.
//! - `DELETE /api/projects/{id}` needs the `projects.delete` permission (owner/admin).
//! - `GET /api/members` is owner-only.
//!
//! Every URL is in `src/routes/`: `web.rs` for pages, `api.rs` for the JSON API.

pub mod routes;

use chyabrung::jobs::{Job, JobContext, Queue, Scheduler, Worker};
use chyabrung::mail::{Mail, Mailer, Templates};
use chyabrung::prelude::*;
use chyabrung::tenancy::{tenancy, DbResolver, Tenant, TenantDb};
use std::time::Duration;

/// Base domain for tenant subdomains.
pub const BASE_DOMAIN: &str = "example.test";

// ---- schema ---------------------------------------------------------------

/// The migrations in `migrations/` (each file has `up` and `down`), built into the app.
pub fn migrator() -> Migrator {
    chyabrung::db::migrations!()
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
    #[validate(required, min = 8, max = 128)]
    password: String,
}

#[derive(Deserialize, Validate)]
struct Login {
    #[validate(required, email)]
    email: String,
    #[validate(required, max = 128)]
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
    #[validate(required, min = 8, max = 128)]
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

async fn signup(db: Db, queue: Queue, input: Signup) -> Result<Created<serde_json::Value>> {
    if ["www", "app", "api", "admin"].contains(&input.workspace.as_str()) {
        return Err(Error::unprocessable("This workspace name is reserved."));
    }
    let hash = password::hash_async(input.password).await?;
    let email = input.email.to_lowercase();
    let (slug, name) = (input.workspace.clone(), input.name.clone());
    let tenant_id = db
        .transaction(|tx| async move {
            let tid = tx.table("tenants").insert_get_id(&json!({ "slug": input.workspace, "name": input.company })).await?;
            tx.table("users")
                .insert(&json!({ "tenant_id": tid.to_string(), "name": input.name, "email": email, "password_hash": hash, "role": "owner" }))
                .await?;
            Ok(tid)
        })
        .await?;
    queue.dispatch(SendWelcomeEmail { email: input.email, name, tenant: slug.clone() }).await?;
    Ok(Created(json!({ "tenant_id": tenant_id, "url": format!("https://{slug}.{BASE_DOMAIN}") })))
}

fn permissions_for(role: &str) -> &'static [&'static str] {
    match role {
        "owner" => &["*"],
        "admin" => &["projects.*", "members.view"],
        _ => &["projects.view", "projects.create"],
    }
}

async fn login(tenant: Tenant, db: Db, session: Session, input: Login) -> Result<Json<serde_json::Value>> {
    #[derive(Deserialize)]
    struct Row {
        id: i64,
        name: String,
        password_hash: String,
        role: String,
    }
    let row: Option<Row> = db.table("users").where_("tenant_id", tenant.id.clone()).where_("email", input.email.to_lowercase()).first().await?;
    let invalid = || Error::unauthorized("Invalid email or password.");
    // Same response time whether or not the email exists.
    if !password::check_async(input.password, row.as_ref().map(|r| r.password_hash.clone())).await {
        return Err(invalid());
    }
    let row = row.ok_or_else(invalid)?;
    session.login(&member_identity(row.id, row.name, &row.role, &tenant))?;
    Ok(Json(json!({ "ok": true, "role": row.role })))
}

/// The identity of a workspace member with their role's permissions.
fn member_identity(id: i64, name: String, role: &str, tenant: &Tenant) -> Identity {
    let mut identity = Identity::new(id.to_string()).with_name(name).with_role(role).with_tenant(tenant.slug.clone());
    for p in permissions_for(role) {
        identity = identity.with_permission(*p);
    }
    identity
}

/// Reload the signed-in member from the database on every request, so a
/// removed member is logged out and a role change applies immediately (the
/// session cookie alone would keep the old role until it expires).
async fn current_member(mut req: Request, next: Next) -> Response {
    #[derive(Deserialize)]
    struct Row {
        id: i64,
        name: String,
        role: String,
    }
    let (Some(id), Some(tenant)) = (req.extensions().get::<Identity>().cloned(), req.extensions().get::<Tenant>().cloned()) else {
        return next(req).await;
    };
    let user_id = id.id.parse::<i64>().unwrap_or_default();
    // `Db::current()` is the database registered with `.state(db)`.
    let found = match Db::current() {
        Ok(db) => db.table("users").where_("id", user_id).where_("tenant_id", tenant.id.clone()).first::<Row>().await,
        Err(e) => Err(e),
    };
    let row = match found {
        Ok(r) => r,
        Err(e) => return e.into_response(),
    };
    match row {
        Some(r) => {
            req.extensions_mut().insert(member_identity(r.id, r.name, &r.role, &tenant));
        }
        None => {
            req.extensions_mut().remove::<Identity>();
            if let Some(session) = req.extensions().get::<Session>() {
                session.logout();
            }
        }
    }
    next(req).await
}

async fn logout(session: Session) -> NoContent {
    session.logout();
    NoContent
}

async fn me(user: Auth, tenant: Tenant) -> Json<serde_json::Value> {
    Json(json!({ "id": user.id, "name": user.name, "roles": user.roles, "tenant": tenant.name }))
}

async fn list_projects(user: Auth, db: TenantDb) -> Result<Json<Vec<serde_json::Value>>> {
    user.authorize("projects.view")?;
    Ok(Json(db.table("projects").select(&["id", "name"]).order_by("id").get().await?))
}

async fn create_project(user: Auth, db: TenantDb, input: NewProject) -> Result<Created<serde_json::Value>> {
    user.authorize("projects.create")?;
    let id = db.insert("projects", &json!({ "name": input.name, "created_at": chyabrung::db::model::now() })).await?;
    Ok(Created(json!({ "id": id, "name": input.name })))
}

async fn delete_project(user: Auth, db: TenantDb, Path(id): Path<i64>) -> Result<NoContent> {
    user.authorize("projects.delete")?;
    match db.table("projects").where_("id", id).delete().await? {
        0 => Err(Error::not_found("Project not found")),
        _ => Ok(NoContent),
    }
}

async fn members(db: TenantDb) -> Result<Json<Vec<Member>>> {
    Ok(Json(db.table("users").select(&["id", "name", "email", "role"]).order_by("id").get().await?))
}

async fn invite(user: Auth, db: TenantDb, input: Invite) -> Result<Created<serde_json::Value>> {
    user.authorize("members.invite")?;
    let role = input.role.unwrap_or_else(|| "member".into());
    if !["admin", "member"].contains(&role.as_str()) {
        return Err(Error::unprocessable("role must be admin or member"));
    }
    let hash = password::hash_async(input.password).await?;
    let email = input.email.to_lowercase();
    let id = db.insert("users", &json!({ "name": input.name, "email": email, "password_hash": hash, "role": role })).await?;
    Ok(Created(json!({ "id": id, "email": email, "role": role })))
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
        .middleware(timeout(Duration::from_secs(30)))
        .middleware(tenancy(BASE_DOMAIN, DbResolver::new(db)).optional().header("x-tenant"))
        .middleware(sessions(key))
        // Workspaces are subdomains of one site, so `SameSite` cookies do not
        // stop one workspace's pages from posting to another: the front end
        // sends the `chy_csrf` cookie back as the `X-CSRF-Token` header.
        .middleware(csrf())
        .routes(routes::routes)
}
