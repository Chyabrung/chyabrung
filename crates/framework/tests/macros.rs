//! Tests for the public macros, through the `chyabrung` facade.

use chyabrung::db::Model as _;
use chyabrung::prelude::*;
use chyabrung::tenancy::{tenancy, StaticResolver, Tenant, TenantDb};
use chyabrung_testing::TestClient;

// ---- controllers ---------------------------------------------------------------

pub struct PostController;

#[controller]
impl PostController {
    /// List posts.
    async fn index() -> &'static str {
        "all posts"
    }

    async fn show(Path(id): Path<i64>) -> String {
        Self::label(id)
    }

    async fn store(Json(v): Json<serde_json::Value>) -> (StatusCode, Json<serde_json::Value>) {
        (StatusCode::CREATED, Json(v))
    }

    async fn update(Path(id): Path<i64>) -> String {
        format!("updated {id}")
    }

    async fn destroy(Path(_id): Path<i64>) -> StatusCode {
        StatusCode::NO_CONTENT
    }

    /// Publish a post.
    async fn publish(Path(id): Path<i64>) -> String {
        format!("published {id}")
    }

    // Not a route: a plain helper.
    fn label(id: i64) -> String {
        format!("post {id}")
    }
}

async fn tag_admin(req: Request, next: Next) -> Response {
    let mut res = next(req).await;
    res.headers_mut().insert("x-admin", "1".parse().unwrap());
    res
}

pub struct AdminController;

#[controller]
impl AdminController {
    async fn stats() -> &'static str {
        "stats"
    }
}

async fn hello(Path(name): Path<String>) -> String {
    format!("Hello, {name}!")
}

fn routes(route: &mut Route) {
    route.get("/hello/{name}", hello).name("hello");
    route.resource("/posts", PostController);
    route.post("/posts/{id}/publish", PostController::publish).name("posts.publish");
    route.prefix("/api").middleware(tag_admin).group(|route| {
        route.get("/admin/stats", AdminController::stats);
    });
}

#[tokio::test]
async fn controllers_and_resources() {
    let c = TestClient::new(App::bare().routes(routes));
    c.get("/hello/Ann").send().await.assert_ok().assert_see("Hello, Ann!");
    c.get("/posts").send().await.assert_ok().assert_see("all posts");
    c.get("/posts/7").send().await.assert_ok().assert_see("post 7");
    c.post("/posts").json(&json!({"a": 1})).send().await.assert_status(201).assert_json_path("a", 1);
    c.put("/posts/3").send().await.assert_ok().assert_see("updated 3");
    c.patch("/posts/3").send().await.assert_ok().assert_see("updated 3");
    c.delete("/posts/3").send().await.assert_status(204);
    c.post("/posts/3/publish").send().await.assert_ok().assert_see("published 3");
    // No `create` or `edit` methods, so no such routes.
    c.get("/posts/create").send().await.assert_status(400);
    c.get("/api/admin/stats").send().await.assert_ok().assert_header("x-admin", "1");
    let svc = c.service();
    assert_eq!(svc.url_for("posts.index", &[]).unwrap(), "/posts");
    assert_eq!(svc.url_for("posts.show", &[("id", "9")]).unwrap(), "/posts/9");
    assert_eq!(svc.url_for("posts.destroy", &[("id", "9")]).unwrap(), "/posts/9");
    assert_eq!(svc.url_for("hello", &[("name", "x")]).unwrap(), "/hello/x");
}

#[test]
fn controller_methods_document_themselves() {
    let spec = App::bare().routes(routes).openapi_spec(&OpenApi::new("T", "1"));
    let index = &spec["paths"]["/posts"]["get"];
    assert_eq!(index["summary"], "List posts.");
    assert_eq!(index["tags"][0], "Post");
    assert_eq!(index["operationId"], "post_index");
    assert!(spec["paths"]["/posts"]["post"]["responses"]["201"].is_object(), "store answers 201");
    assert!(spec["paths"]["/posts/{id}"]["delete"]["responses"]["204"].is_object(), "destroy answers 204");
    assert_eq!(spec["paths"]["/posts/{id}"]["get"]["parameters"][0]["name"], "id");
    assert_eq!(spec["paths"]["/posts/{id}/publish"]["post"]["summary"], "Publish a post.");
}

// ---- validation --------------------------------------------------------------

fn not_admin(s: &String) -> std::result::Result<(), String> {
    if s == "admin" {
        Err("This username is reserved.".into())
    } else {
        Ok(())
    }
}

#[derive(Debug, Deserialize, Validate)]
struct SignUp {
    #[validate(required, min = 2, max = 20)]
    name: String,
    #[validate(required, email)]
    email: String,
    #[validate(regex = "^[a-z0-9_]+$", custom = "not_admin")]
    username: String,
    #[validate(min = 18, message = "You must be an adult.")]
    age: u32,
    #[validate(url)]
    website: Option<String>,
    #[validate(length(max = 3))]
    tags: Vec<String>,
}

#[test]
fn validation_rules() {
    let ok = SignUp {
        name: "Ann".into(),
        email: "ann@example.com".into(),
        username: "ann_1".into(),
        age: 30,
        website: None,
        tags: vec![],
    };
    assert!(ok.validate().is_ok());
    let bad = SignUp {
        name: "A".into(),
        email: "nope".into(),
        username: "admin".into(),
        age: 12,
        website: Some("ftp://x".into()),
        tags: vec!["a".into(), "b".into(), "c".into(), "d".into()],
    };
    let e = bad.validate().unwrap_err();
    assert_eq!(e.get("name").unwrap()[0], "The name field must be at least 2 characters.");
    assert!(e.get("email").is_some());
    assert_eq!(e.get("username").unwrap(), &["This username is reserved.".to_string()]);
    assert_eq!(e.get("age").unwrap(), &["You must be an adult.".to_string()]);
    assert!(e.get("website").is_some());
    assert_eq!(e.get("tags").unwrap()[0], "The tags field may not be greater than 3 items.");
}

#[tokio::test]
async fn input_types_are_validated() {
    let app = App::bare().routes(|route| {
        route.post("/signup", |s: SignUp| async move { s.name });
    });
    let c = TestClient::new(app);
    c.post("/signup")
        .json(&json!({"name": "A", "email": "x", "username": "ok", "age": 20, "tags": []}))
        .send()
        .await
        .assert_invalid("name")
        .assert_invalid("email");
    c.post("/signup")
        .json(&json!({"name": "Ann", "email": "a@b.co", "username": "ok", "age": 20, "tags": []}))
        .send()
        .await
        .assert_ok()
        .assert_see("Ann");
}

// ---- models --------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, Model)]
#[model(timestamps)]
struct Category {
    id: i64,
    name: String,
    created_at: Option<String>,
    updated_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Model)]
#[model(table = "products")]
struct Product {
    #[model(primary_key)]
    sku: String,
    category_id: i64,
    #[model(skip)]
    #[serde(default)]
    computed: Option<String>,
}

#[tokio::test]
async fn model_derive() {
    assert_eq!(Category::TABLE, "categories");
    assert_eq!(Product::TABLE, "products");
    assert_eq!(Product::PRIMARY_KEY, "sku");
    assert_eq!(Product::columns(), &["sku", "category_id"]);

    let db = Db::memory().await.unwrap();
    let mut s = Schema::new(db.dialect());
    s.create("categories", |t| {
        t.id();
        t.string("name");
        t.timestamps();
    });
    s.create("products", |t| {
        t.string("sku");
        t.foreign_id("category_id");
    });
    for st in s.statements() {
        db.execute(st, Vec::<Value>::new()).await.unwrap();
    }
    let c = Category::on(&db).create(&json!({"name": "Drums"})).await.unwrap();
    assert!(c.created_at.is_some());
    Product::on(&db).create(&Product { sku: "CHY-1".into(), category_id: c.id, computed: Some("x".into()) }).await.unwrap();
    // Build the query inside the scope: it picks its database when it is created.
    let products = db.scope(async { c.has_many::<Product>("category_id").get().await }).await.unwrap();
    assert_eq!(products[0].sku, "CHY-1");
    let found = Product::on(&db).find("CHY-1").await.unwrap();
    assert_eq!(found.category_id, c.id);
}

// ---- server functions + file routes --------------------------------------------

#[server]
pub async fn double(n: i64) -> std::result::Result<i64, ServerFnError> {
    let factor: i64 = chyabrung::ui::server_fn::state::<i64>()?;
    if n < 0 {
        return Err(ServerFnError::with_status(400, "negative"));
    }
    Ok(n * factor)
}

#[server(name = "greet")]
pub async fn greet_user() -> Result<String> {
    Ok("hi".to_string())
}

mod routes {
    chyabrung::ui::file_routes!("tests/fixtures/app");
}

#[tokio::test]
async fn server_function_macro() {
    // Direct call on the server runs the body.
    let app = App::bare().state(2i64).server_functions();
    let c = TestClient::new(app);
    c.post("/_chy/fn/double").json(&json!({"n": 21})).send().await.assert_ok().assert_json(json!(42));
    c.post("/_chy/fn/double").json(&json!({"n": -1})).send().await.assert_status(400);
    c.post("/_chy/fn/greet").header("content-type", "application/json").send().await.assert_ok().assert_json(json!("hi"));
}

#[tokio::test]
async fn file_based_routing() {
    let pages = routes::pages();
    let mut paths = pages.paths();
    paths.sort();
    assert_eq!(paths, vec!["/", "/about", "/pricing", "/users/{id}"]);
    let app = App::bare().pages(pages);
    let c = TestClient::new(app);
    c.get("/").html().send().await.assert_ok().assert_see("<title>Home</title>").assert_see("root-layout");
    c.get("/about").html().send().await.assert_ok().assert_see("About us");
    c.get("/pricing").html().send().await.assert_ok().assert_see("Pricing");
    c.get("/users/5").html().send().await.assert_ok().assert_see("User #");
    c.get("/users/abc").html().send().await.assert_status(400);
    c.get("/nowhere").html().send().await.assert_status(404).assert_see("Lost?");
    assert!(routes::pages().static_paths().contains(&"/users/1".to_string()));
}

// ---- tenancy ----------------------------------------------------------------------

#[tokio::test]
async fn subdomain_tenancy_and_scoping() {
    let db = Db::memory().await.unwrap();
    db.execute("CREATE TABLE notes (id INTEGER PRIMARY KEY AUTOINCREMENT, tenant_id TEXT NOT NULL, body TEXT NOT NULL)", Vec::<Value>::new())
        .await
        .unwrap();
    let resolver = StaticResolver::new().tenant(Tenant::new("1", "acme", "Acme")).tenant(Tenant::new("2", "globex", "Globex"));
    let app = App::bare()
        .state(db)
        .middleware(tenancy("example.com", resolver))
        .routes(|route| {
            route.get("/", |t: Tenant| async move { t.name });
            route.post("/notes", |tdb: TenantDb, Json(v): Json<serde_json::Value>| async move {
                tdb.insert("notes", &json!({"body": v["body"]})).await.map(|id| id.to_string())
            });
            route.get("/notes", |tdb: TenantDb| async move {
                tdb.table("notes").pluck::<String>("body").await.map(Json)
            });
        });
    let c = TestClient::new(app);
    c.get("/").host("acme.example.com").send().await.assert_ok().assert_see("Acme");
    c.get("/").host("nope.example.com").send().await.assert_not_found();
    c.get("/").host("example.com").send().await.assert_not_found();
    c.post("/notes").host("acme.example.com").json(&json!({"body": "acme note"})).send().await.assert_ok();
    c.post("/notes").host("globex.example.com").json(&json!({"body": "globex note"})).send().await.assert_ok();
    c.get("/notes").host("acme.example.com").send().await.assert_json(json!(["acme note"]));
    c.get("/notes").host("globex.example.com").send().await.assert_json(json!(["globex note"]));
}

// ---- OpenAPI ----------------------------------------------------------------------

#[allow(dead_code)]
mod docs_api {
    use chyabrung::openapi::{OpenApi, ToSchema};
    use chyabrung::prelude::*;

    /// A new article.
    #[derive(Debug, Deserialize, Validate)]
    #[serde(rename_all = "camelCase")]
    pub struct ArticleRequest {
        /// The headline.
        #[validate(required, min = 3, max = 200)]
        pub title: String,
        #[validate(email)]
        pub author_email: Option<String>,
        #[serde(default)]
        pub draft: bool,
    }

    #[derive(Debug, Deserialize, Validate)]
    pub struct ListQuery {
        #[validate(min = 1)]
        pub page: Option<u64>,
    }

    #[derive(Debug, Clone, Serialize, Deserialize, Model)]
    pub struct Article {
        pub id: i64,
        pub title: String,
        #[serde(skip_serializing)]
        pub secret: String,
    }

    #[derive(Serialize, ToSchema)]
    #[serde(rename_all = "lowercase")]
    pub enum Status {
        Draft,
        Published,
    }

    pub struct ArticleController;

    #[controller]
    impl ArticleController {
        /// List articles.
        ///
        /// Newest first.
        async fn index(_q: ListQuery) -> Result<Json<Vec<Article>>> {
            Ok(Json(vec![]))
        }

        async fn show(Path(id): Path<i64>) -> Json<Article> {
            Json(Article { id, title: "t".into(), secret: "s".into() })
        }

        /// Create an article.
        async fn store(a: ArticleRequest) -> Created<Article> {
            Created(Article { id: 1, title: a.title, secret: String::new() })
        }

        async fn destroy(Path(_id): Path<i64>) -> StatusCode {
            StatusCode::NO_CONTENT
        }

        async fn status() -> Json<Status> {
            Json(Status::Draft)
        }
    }

    pub fn app() -> App {
        App::bare()
            .routes(|route| {
                route.get("/articles/status", ArticleController::status);
                route.resource("/articles", ArticleController);
                route.get("/plain/{slug}", |Path(s): Path<String>| async move { s }).doc(|d| d.summary("Plain route").tag("Misc"));
                route.get("/hidden", || async { "x" }).doc(|d| d.hidden());
            })
            .openapi(OpenApi::new("Test API", "1.2.3"))
    }

    pub fn status_schema() -> serde_json::Value {
        let mut c = chyabrung::openapi::Components::default();
        Status::schema(&mut c);
        c.schemas()["Status"].clone()
    }
}

#[tokio::test]
async fn openapi_spec_and_docs_page() {
    let c = TestClient::new(docs_api::app());
    let spec: serde_json::Value = c.get("/openapi.json").send().await.assert_ok().json();
    assert_eq!(spec["openapi"], "3.1.0");
    assert_eq!(spec["info"]["version"], "1.2.3");

    let index = &spec["paths"]["/articles"]["get"];
    assert_eq!(index["summary"], "List articles.");
    assert_eq!(index["description"], "Newest first.");
    assert_eq!(index["tags"][0], "Article");
    assert_eq!(index["operationId"], "article_index");
    assert_eq!(index["parameters"][0]["name"], "page");
    assert_eq!(index["parameters"][0]["in"], "query");
    assert_eq!(index["parameters"][0]["required"], false);
    assert!(index["responses"]["422"].is_object());
    assert_eq!(index["responses"]["200"]["content"]["application/json"]["schema"]["items"]["$ref"], "#/components/schemas/Article");

    let store = &spec["paths"]["/articles"]["post"];
    assert_eq!(store["requestBody"]["content"]["application/json"]["schema"]["$ref"], "#/components/schemas/ArticleRequest");
    assert!(store["responses"]["201"].is_object());

    let show = &spec["paths"]["/articles/{id}"]["get"];
    assert_eq!(show["parameters"][0]["schema"]["type"], "integer");
    assert!(show["responses"]["404"].is_object());
    assert!(spec["paths"]["/articles/{id}"]["delete"]["responses"]["204"].is_object());

    let req = &spec["components"]["schemas"]["ArticleRequest"];
    assert_eq!(req["description"], "A new article.");
    assert_eq!(req["properties"]["title"]["minLength"], 3);
    assert_eq!(req["properties"]["title"]["maxLength"], 200);
    assert_eq!(req["properties"]["title"]["description"], "The headline.");
    assert_eq!(req["properties"]["authorEmail"]["format"], "email");
    assert_eq!(req["required"], json!(["title"]));

    let article = &spec["components"]["schemas"]["Article"];
    assert!(article["properties"].get("secret").is_none(), "skip_serializing fields stay out of responses");
    assert_eq!(docs_api::status_schema()["enum"], json!(["draft", "published"]));

    assert_eq!(spec["paths"]["/plain/{slug}"]["get"]["summary"], "Plain route");
    assert!(spec["paths"].get("/hidden").is_none());
    assert!(spec["paths"].get("/openapi.json").is_none());

    c.get("/docs").html().send().await.assert_ok().assert_see("swagger-ui").assert_see("/openapi.json");
}

/// Deriving `Validate` with `Model` or `ToSchema` emits one `ToSchema` impl.
#[allow(dead_code)]
mod combined_derives {
    use chyabrung::openapi::ToSchema;
    use chyabrung::prelude::*;

    #[derive(Debug, Clone, Serialize, Deserialize, Validate, Model)]
    pub struct Tag {
        pub id: i64,
        #[validate(min = 2)]
        pub name: String,
    }

    #[derive(Debug, Deserialize, Validate, ToSchema)]
    pub struct Both {
        #[validate(min = 1)]
        pub x: i64,
    }

    #[derive(Debug, Clone, Serialize, Deserialize, Validate, Model)]
    #[model(no_schema)]
    pub struct NoRules {
        pub id: i64,
    }

    #[test]
    fn one_schema_each() {
        let mut c = chyabrung::openapi::Components::default();
        Tag::schema(&mut c);
        assert_eq!(c.schemas()["Tag"]["properties"]["name"]["minLength"], 2);
    }
}
