//! Tenants never see or change what belongs to another tenant, in a shared
//! database and in databases of their own. Set `TEST_DATABASE_URL` to run the
//! shared one on PostgreSQL or MySQL.

use chyabrung::futures_util::{future::BoxFuture, stream, FutureExt, StreamExt};
use chyabrung::prelude::*;
use chyabrung::tenancy::*;
use chyabrung_testing::{test_db_with, TestClient};
use std::sync::{Arc, Mutex};

const A: &str = "acme.example.com";
const B: &str = "globex.example.com";

#[path = "../../cli/assets/migrations/api_tokens.rs"]
mod api_tokens;

mod tables {
    use chyabrung::db::Schema;

    pub fn up(schema: &mut Schema) {
        schema.create("tenants", |table| {
            table.id();
            table.string("slug").unique();
            table.string("name");
            table.string("database_url").nullable();
        });
        schema.create("users", |table| {
            table.id();
            table.big_integer("tenant_id");
            table.string("name");
        });
        schema.create("projects", |table| {
            table.id();
            table.big_integer("tenant_id");
            table.string("title");
            table.timestamp("deleted_at").nullable();
        });
        schema.create("tasks", |table| {
            table.id();
            table.big_integer("tenant_id");
            table.big_integer("project_id");
            table.string("name");
        });
        schema.create("sessions", |table| {
            table.string("id").primary();
            table.string("user_id").nullable();
            table.text("data");
            table.string("refresh_hash").nullable();
            table.big_integer("last_active_at");
            table.big_integer("expires_at");
            table.boolean("ended").default(false);
        });
        super::api_tokens::up(schema);
    }

    pub fn down(schema: &mut Schema) {
        for table in ["tasks", "projects", "users", "tenants", "sessions"] {
            schema.drop_if_exists(table);
        }
        super::api_tokens::down(schema);
    }
}

fn migrator() -> Migrator {
    Migrator::new().add("20270101000000_tables", tables::up, tables::down)
}

#[model]
struct User {
    id: i64,
    tenant_id: i64,
    name: String,
}

impl User {
    fn identity(&self) -> Identity {
        Identity::new(self.id.to_string()).in_this_tenant()
    }
    fn without_tenant(&self) -> Identity {
        Identity::new(self.id.to_string())
    }
}

#[model]
struct Project {
    id: i64,
    tenant_id: i64,
    title: String,
    deleted_at: Option<String>,
    #[has_many]
    tasks: Vec<Task>,
    tasks_count: Option<i64>,
}

#[model]
struct Task {
    id: i64,
    tenant_id: i64,
    project_id: i64,
    name: String,
}

#[derive(Deserialize, Validate)]
struct NewProject {
    #[validate(required, unique("projects", "title"))]
    title: String,
}

#[derive(Deserialize, Validate)]
struct NewTask {
    #[validate(exists("projects", "id"))]
    project_id: i64,
}

#[derive(Serialize, Deserialize)]
struct ListProjects;

type Seen = Arc<Mutex<String>>;

#[async_trait]
impl Job for ListProjects {
    const NAME: &'static str = "list_projects";
    fn max_attempts(&self) -> u32 {
        1
    }
    async fn handle(&self, ctx: &JobContext) -> Result<()> {
        let titles = titles().await?;
        *ctx.state::<Seen>()?.lock().unwrap() = titles;
        Ok(())
    }
}

async fn titles() -> Result<String> {
    let rows = Project::query().order_by("id").get().await?;
    Ok(rows.into_iter().map(|p| p.title).collect::<Vec<_>>().join(","))
}

fn jwt() -> Jwt {
    Jwt::new(b"0123456789abcdef0123456789abcdef".to_vec()).unwrap()
}

fn routes(route: &mut Route) {
    route.get("/", |t: Option<Tenant>| async move { t.map_or("main site".to_string(), |t| t.name) });
    route.get("/titles", titles);
    route.get("/everything", || without_tenant(titles()));
    route.get("/projects/{project}", |project: Project| async move { project.title });
    route.delete("/projects/{project}", |project: Project| async move { project.delete().await.map(|_| NoContent) });
    route.post("/projects", |input: NewProject| async move {
        Project::create(&json!({ "title": input.title, "tenant_id": 99 })).await.map(Json)
    });
    route.post("/tasks", |input: NewTask| async move { input.project_id.to_string() });
    route.get("/tenant-db", |db: TenantDb| async move {
        db.table("projects").order_by("id").pluck::<String>("title").await.map(|t| t.join(","))
    });
    route.get("/app-db", |db: Db| async move {
        db.table("projects").order_by("id").pluck::<String>("title").await.map(|t| t.join(","))
    });
    route.get("/spawned", || async { chyabrung::task::spawn(titles()).await.unwrap() });
    route.get("/sse-channel", || async {
        Sse::channel(|sender| async move { sender.send(titles().await?).await })
    });
    route.get("/sse-stream", || async {
        Sse::new(stream::once(async { Event::default().data(titles().await.unwrap_or_else(|e| e.message().to_string())) }))
    });
    route.get("/cached", |t: Tenant| async move { Cache::remember("who", 5.minutes(), || async move { Ok(t.name) }).await });
    route.get("/memo", |t: Tenant| async move {
        Cache::put("memo", &t.name, 5.minutes()).await?;
        let first: Option<String> = Cache::memo()?.get("memo").await?;
        Cache::put("memo", "changed", 5.minutes()).await?;
        let again: Option<String> = Cache::memo()?.get("memo").await?;
        Ok::<_, Error>(format!("{} {}", first.unwrap_or_default(), again.unwrap_or_default()))
    });
    route.get("/limited", || async { "ok" }).middleware(Throttle::per_minute(2).bucket("limited"));
    route.get("/attempt", || async { rate_limit::attempt("key", Limit::per_hour(1)).await?.map(|_| "ok").map_err(Error::from) });
    route.get("/job", |queue: Queue| async move { queue.dispatch(ListProjects).await });
    route.get("/refresh", || async { live::refresh("projects") });
    route.get("/login/{id}", |session: Session, user: User| async move { session.login(&user.identity()) });
    route.get("/plain-login/{id}", |session: Session, user: User| async move { session.login(&user.without_tenant()) });
    route.get("/token/{id}", |tokens: Tokens, user: User| async move { tokens.login(&user.identity()).await.map(Json) });
    route.get("/me", |user: Auth<User>| async move { user.name.clone() }).middleware(require_auth());
    route.middleware(authenticate().jwt(jwt())).group(|route| {
        route.get("/late", |user: Auth| async move { user.id.clone() });
    });
}

struct Shop {
    client: TestClient,
    db: Db,
    queue: Queue,
}

fn shop(databases: Option<TenantDatabases>, change: fn(Tenancy) -> Tenancy) -> BoxFuture<'static, Shop> {
    Box::pin(make_shop(databases, change))
}

async fn make_shop(databases: Option<TenantDatabases>, change: fn(Tenancy) -> Tenancy) -> Shop {
    let db = test_db_with(&migrator()).await;
    for (slug, name) in [("acme", "Acme"), ("Globex", "Globex")] {
        db.table("tenants").insert(&json!({ "slug": slug, "name": name })).await.unwrap();
    }
    for (tenant, title) in [(1, "a1"), (1, "a2"), (2, "b1")] {
        let id = db.table("projects").insert_get_id(&json!({ "tenant_id": tenant, "title": title })).await.unwrap();
        db.table("tasks").insert(&json!({ "tenant_id": tenant, "project_id": id, "name": title })).await.unwrap();
        // A wrong row: a task of one tenant at the project of another.
        db.table("tasks").insert(&json!({ "tenant_id": 3 - tenant, "project_id": id, "name": "foreign" })).await.unwrap();
        db.table("users").insert(&json!({ "tenant_id": tenant, "name": title })).await.unwrap();
    }
    let queue = Queue::memory();
    let mut app = App::bare().state(db.clone()).state(queue.clone()).state(jwt());
    if let Some(databases) = databases {
        app = app.state(databases);
    }
    let key = Key::generate();
    let app = app
        .middleware(change(tenancy("example.com", DbResolver::new(db.clone()))))
        .middleware(database_sessions(key))
        .middleware(authenticate().jwt(jwt()).api_tokens(User::without_tenant))
        .middleware(tenant_guard())
        .routes(routes);
    Shop { client: TestClient::new(app), db, queue }
}

impl Shop {
    async fn get(&self, host: &str, path: &str) -> (u16, String) {
        let res = Box::pin(self.client.get(path).host(host).send()).await;
        (res.status.as_u16(), res.text())
    }
    async fn see(&self, host: &str, path: &str) -> String {
        let (status, text) = self.get(host, path).await;
        assert_eq!(status, 200, "{host}{path}: {text}");
        text
    }
}

#[chyabrung::test]
async fn models_keep_to_the_tenant() {
    let shop = shop(None, |t| t).await;
    for path in ["/titles", "/tenant-db", "/spawned"] {
        assert_eq!(shop.see(A, path).await, "a1,a2", "{path}");
        assert_eq!(shop.see(B, path).await, "b1", "{path}");
    }
    for path in ["/sse-channel", "/sse-stream"] {
        assert_eq!(shop.see(B, path).await, "data: b1\n\n", "{path}");
    }
    assert_eq!(shop.see(A, "/everything").await, "a1,a2,b1");
    assert_eq!(shop.see(A, "/projects/1").await, "a1");
    assert_eq!(shop.get(A, "/projects/3").await.0, 404);
    assert_eq!(shop.client.delete("/projects/3").host(A).csrf().send().await.status.as_u16(), 404);

    // A title another tenant has is free, and the tenant comes from the address.
    let add = |host: &'static str, title: &'static str| Box::pin(shop.client.post("/projects").host(host).csrf().json(&json!({ "title": title })).send());
    add(A, "b1").await.assert_ok().assert_json_path("tenant_id", 1);
    add(A, "a1").await.assert_invalid("title");
    let task = |project: i64| Box::pin(shop.client.post("/tasks").host(A).csrf().json(&json!({ "project_id": project })).send());
    task(1).await.assert_ok();
    task(3).await.assert_invalid("project_id");
}

#[chyabrung::test]
async fn every_way_to_use_a_model_keeps_to_the_tenant() {
    let shop = shop(None, |t| t).await;
    let tenants = Tenants::new(DbResolver::new(shop.db.clone()));
    let mut foreign = Project::on(&shop.db).find(3).await.unwrap();
    let work = Box::pin(async {
        assert_eq!(Project::query().where_("title", "none").or_where("title", "b1").count().await?, 0);
        assert_eq!(Project::query().where_("title", "b1").update(&json!({ "title": "stolen" })).await?, 0);
        assert!(Project::query().builder().increment("tenant_id", 1).await.is_err());
        assert_eq!(Project::query().paginate(1, 1).await?.total, 2);

        let mine = Project::with(&["tasks"]).with_count(&["tasks"]).find(1).await?;
        assert_eq!(mine.tasks.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["a1"]);
        assert_eq!(mine.tasks_count, Some(1));
        assert_eq!(Project::query().where_has("tasks", |q| q.where_("name", "foreign")).count().await?, 0);
        assert_eq!(mine.tasks().count().await?, 1);
        assert_eq!(mine.tasks().create(&json!({ "name": "new" })).await?.tenant_id, 1);

        // A row of another tenant that the code holds already.
        foreign.title = "stolen".into();
        assert_eq!(foreign.save().await.unwrap_err().status().as_u16(), 404);
        foreign.delete().await?;
        foreign.force_delete().await?;

        // A row does not move to another tenant.
        let mut own = Project::find(1).await?;
        own.tenant_id = 2;
        own.title = "renamed".into();
        own.save().await?;
        assert_eq!(Project::find(1).await?.title, "renamed");

        let all = without_tenant(async { Project::query().count().await }).await?;
        assert_eq!(all, 3);
        // Inside a transaction too.
        let db = Db::current()?;
        db.transaction(|_| async { Project::create(&json!({ "title": "tx" })).await.map(|p| assert_eq!(p.tenant_id, 1)) }).await
    });
    Box::pin(shop.db.scope(tenants.run("ACME", work))).await.unwrap();
    assert_eq!(Project::on(&shop.db).find(3).await.unwrap().title, "b1");

    let seen = Mutex::new(Vec::new());
    let count = tenants.each(|tenant| {
        let seen = &seen;
        async move {
            let count = Project::query().count().await?;
            seen.lock().unwrap().push((tenant.name, count));
            Ok(())
        }
    });
    shop.db.scope(count).await.unwrap();
    let mut seen = seen.into_inner().unwrap();
    seen.sort();
    assert_eq!(seen, [("Acme".to_string(), 3), ("Globex".to_string(), 1)]);
    assert!(tenants.run("nobody", async { Ok(()) }).await.unwrap_err().message().contains("Unknown tenant"));
    assert!(tenants.migrate(&migrator()).await.unwrap_err().message().contains(".databases("));
}

#[chyabrung::test]
async fn cache_limits_and_live_updates_are_per_tenant() {
    let shop = shop(None, |t| t).await;
    assert_eq!((shop.see(A, "/cached").await, shop.see(B, "/cached").await), ("Acme".into(), "Globex".into()));
    assert_eq!(shop.see(A, "/memo").await, "Acme Acme");
    for path in ["/limited", "/attempt"] {
        while shop.get(A, path).await.0 == 200 {}
        assert_eq!(shop.get(A, path).await.0, 429, "{path}");
        assert_eq!(shop.get(B, path).await.0, 200, "{path}");
    }

    let tenants = Tenants::new(DbResolver::new(shop.db.clone()));
    let mut theirs = tenants.run("globex", async { Ok(live::changes("projects")) }).await.unwrap();
    let mut mine = tenants.run("acme", async { Ok(live::changes("projects")) }).await.unwrap();
    shop.see(A, "/refresh").await;
    assert!(mine.next().now_or_never().is_some());
    assert!(theirs.next().now_or_never().is_none());
}

#[chyabrung::test]
async fn logins_belong_to_a_tenant() {
    let shop = shop(None, |t| t).await;
    let c = &shop.client;
    shop.see(A, "/login/1").await;
    assert_eq!(shop.see(A, "/me").await, "a1");
    assert_eq!(shop.get(B, "/titles").await.0, 403);
    c.clear_cookies();

    let (status, message) = shop.get(A, "/plain-login/1").await;
    assert_eq!(status, 500, "{message}");
    c.clear_cookies();

    let pair: serde_json::Value = serde_json::from_str(&shop.see(A, "/token/1").await).unwrap();
    let access = pair["access_token"].as_str().unwrap();
    c.get("/me").host(A).bearer(access).send().await.assert_ok().assert_see("a1");
    c.get("/me").host(B).bearer(access).send().await.assert_forbidden();

    // The users table has a `tenant_id`, so the owner of an API token is known too.
    let token = shop.db.scope(async { ApiToken::create(1, "script").await.unwrap() }).await.token;
    c.get("/me").host(A).bearer(&token).send().await.assert_ok().assert_see("a1");
    c.get("/me").host(B).bearer(&token).send().await.assert_unauthorized();
}

#[chyabrung::test]
async fn the_guard_also_counts_when_it_comes_first() {
    let app = App::bare()
        .middleware(tenancy("example.com", StaticResolver::new().tenant(Tenant::new("1", "acme", "Acme")).tenant(Tenant::new("2", "globex", "Globex"))))
        .middleware(tenant_guard())
        .routes(routes);
    let c = TestClient::new(app);
    let token = jwt().issue(&Identity::new("7").with_tenant("acme")).unwrap();
    c.get("/late").host(A).bearer(&token).send().await.assert_ok();
    c.get("/late").host(B).bearer(&token).send().await.assert_forbidden();
}

#[chyabrung::test]
async fn jobs_run_for_their_tenant() {
    let shop = shop(None, |t| t).await;
    let seen = Seen::default();
    let worker = Worker::new(shop.queue.clone()).register::<ListProjects>().state(seen.clone());
    for (host, want) in [(A, "a1,a2"), (B, "b1")] {
        shop.see(host, "/job").await;
        shop.db.scope(worker.drain()).await.unwrap();
        assert_eq!(*seen.lock().unwrap(), want);
    }
    // A tenant that is gone.
    shop.see(B, "/job").await;
    shop.db.table("tenants").where_("name", "Globex").delete().await.unwrap();
    let worker = worker.tenants(Tenants::new(DbResolver::new(shop.db.clone())));
    shop.db.scope(worker.drain()).await.unwrap();
    assert_eq!(shop.queue.failed().await.unwrap()[0].last_error.as_deref(), Some("Unknown tenant `Globex`"));
}

#[chyabrung::test]
async fn addresses() {
    let shop = shop(None, |t| t.optional().header("X-Tenant").trust_forwarded_host(true)).await;
    for host in [A, "ACME.Example.COM:8080", "acme.localhost:2007"] {
        assert_eq!(shop.see(host, "/").await, "Acme", "{host}");
    }
    assert_eq!(shop.see(B, "/").await, "Globex", "written as `Globex` in the table");
    for host in ["example.com", "www.example.com", "x.acme.example.com"] {
        assert_eq!(shop.see(host, "/").await, "main site", "{host}");
    }
    assert_eq!(shop.get("nobody.example.com", "/").await.0, 404);
    let ask = |name: &'static str, value: &'static str| shop.client.get("/").host("api.example.com").header(name, value).send();
    ask("x-tenant", "ACME").await.assert_ok().assert_see("Acme");
    ask("x-forwarded-host", "acme.example.com, proxy.internal").await.assert_ok().assert_see("Acme");

    // On the main site, a login of a tenant says nothing.
    let token = jwt().issue(&Identity::new("1").with_tenant("acme")).unwrap();
    shop.client.get("/").host("example.com").bearer(&token).send().await.assert_forbidden();
    let token = jwt().issue(&Identity::new("1")).unwrap();
    shop.client.get("/").host("example.com").bearer(&token).send().await.assert_ok();

    let fixed = StaticResolver::new().tenant(Tenant::new("1", "Acme", "Acme"));
    let c = TestClient::new(App::bare().middleware(tenancy("example.com", fixed)).routes(routes));
    c.get("/").host(A).send().await.assert_ok().assert_see("Acme");
}

#[chyabrung::test]
async fn a_database_for_each_tenant() {
    let dir = tempfile::tempdir().unwrap();
    let dbs = TenantDatabases::new(format!("sqlite://{}/{{tenant}}.db", dir.path().display().to_string().replace('\\', "/")));
    let shop = shop(Some(dbs.clone()), |t| t).await;
    let tenants = Tenants::new(DbResolver::new(shop.db.clone())).databases(dbs);
    tenants.migrate(&migrator()).await.unwrap();
    tenants
        .each(|tenant| async move {
            // Its rows do not need a right `tenant_id`.
            Db::current()?.table("users").insert(&json!({ "tenant_id": 0, "name": format!("{} user", tenant.name) })).await?;
            Project::create(&json!({ "tenant_id": 0, "title": tenant.name })).await.map(|_| ())
        })
        .await
        .unwrap();

    for path in ["/titles", "/tenant-db", "/spawned"] {
        assert_eq!((shop.see(A, path).await, shop.see(B, path).await), ("Acme".into(), "Globex".into()), "{path}");
    }
    for path in ["/sse-channel", "/sse-stream"] {
        assert_eq!((shop.see(A, path).await, shop.see(B, path).await), ("data: Acme\n\n".into(), "data: Globex\n\n".into()), "{path}");
    }
    for path in ["/everything", "/app-db"] {
        assert_eq!(shop.see(A, path).await, "a1,a2,b1", "{path}");
    }
    assert_eq!((shop.see(A, "/cached").await, shop.see(B, "/cached").await), ("Acme".into(), "Globex".into()));

    // The users of this database are the users of the tenant.
    shop.see(A, "/plain-login/1").await;
    assert_eq!(shop.see(A, "/me").await, "Acme user");
    assert_ne!(shop.get(B, "/me").await.0, 200);
    shop.client.clear_cookies();
    let token = tenants.run("acme", async { ApiToken::create(1, "script").await }).await.unwrap().token;
    shop.client.get("/me").host(A).bearer(&token).send().await.assert_ok().assert_see("Acme user");
    shop.client.get("/me").host(B).bearer(&token).send().await.assert_unauthorized();

    let seen = Seen::default();
    shop.see(A, "/job").await;
    let worker = Worker::new(shop.queue.clone()).register::<ListProjects>().state(seen.clone());
    worker.drain().await.unwrap();
    assert!(shop.queue.failed().await.unwrap()[0].last_error.as_ref().unwrap().contains(".tenants("));
    shop.queue.retry_all_failed().await.unwrap();
    worker.tenants(tenants.clone()).drain().await.unwrap();
    assert_eq!(*seen.lock().unwrap(), "Acme");
}

/// On the server of `TEST_DATABASE_URL` too, which then needs a user who may create databases.
#[chyabrung::test]
async fn creates_the_database_of_a_tenant() {
    let dir = tempfile::tempdir().unwrap();
    let file = format!("sqlite://{}/tenants/acme.sqlite", dir.path().display().to_string().replace('\\', "/"));
    assert!(Db::create_database(&file).await.unwrap());
    assert!(!Db::create_database(&file).await.unwrap());

    let Ok(server) = std::env::var("TEST_DATABASE_URL") else { return };
    let name = format!("chy_made_{}-a.b", std::process::id());
    let url = format!("{}/{name}", server.rsplit_once('/').unwrap().0);
    assert!(Db::create_database(&url).await.unwrap());
    assert!(!Db::create_database(&url).await.unwrap());
    let quote = if server.starts_with("mysql") { '`' } else { '"' };
    Db::connect(&url).await.unwrap().close().await;
    Db::connect(&server).await.unwrap().execute_script(&format!("DROP DATABASE {quote}{name}{quote}")).await.unwrap();
}
