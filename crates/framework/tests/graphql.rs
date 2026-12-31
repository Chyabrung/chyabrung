use chyabrung::db::Db;
use chyabrung::futures_util::{SinkExt, Stream, StreamExt};
use chyabrung::graphql::{Context, ID};
use chyabrung::prelude::*;
use chyabrung_testing::{TestClient, TestResponse};
use std::time::Duration;

const NONE: [i64; 0] = [];

/// Somebody who writes.
#[model(graphql, table = "writers")]
pub struct Writer {
    pub id: i64,
    /// The full name.
    pub name: String,
    #[serde(skip_serializing, default)]
    pub password_hash: String,
    #[has_many]
    pub articles: Vec<Article>,
}

#[graphql::choices]
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Draft,
    InReview,
}

#[model(graphql(fields), table = "articles")]
pub struct Article {
    pub id: i64,
    pub writer_id: i64,
    pub title: String,
    pub status: Status,
    pub tags: Vec<String>,
    pub r#type: Option<String>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
    #[belongs_to]
    pub writer: Option<Writer>,
}

#[graphql::fields]
impl Article {
    /// The title in capitals.
    async fn shout(&self) -> String {
        self.title.to_uppercase()
    }
    async fn siblings(&self, #[graphql(default = 10)] limit: i64) -> Result<i64> {
        Ok(Article::query().where_("writer_id", self.writer_id).count().await?.min(limit))
    }
}

#[graphql::input]
#[derive(Debug, Validate)]
pub struct NewArticle {
    pub writer_id: i64,
    #[validate(required, max = 20)]
    pub title: String,
    pub status: Status,
    #[graphql(default)]
    pub tags: Vec<String>,
}

#[graphql::object]
pub struct Stats {
    articles: i64,
    day: Date,
}

struct Query;

#[graphql::object]
impl Query {
    async fn articles(&self) -> Result<Vec<Article>> {
        Article::query().order_by("id").get().await
    }
    async fn article(&self, id: ID) -> Result<Article> {
        Article::find(id.parse::<i64>().map_err(|_| Error::bad_request("Not an id"))?).await
    }
    async fn writers(&self) -> Result<Vec<Writer>> {
        Writer::query().order_by("id").get().await
    }
    async fn stats(&self) -> Result<Stats> {
        Ok(Stats { articles: Article::query().count().await?, day: Date::new(2026, 5, 1)? })
    }
    async fn me(&self, session: Session, user: Option<Auth>) -> Result<Option<String>> {
        let _ = session;
        Ok(user.map(|u| u.id.clone()))
    }
    async fn secret(&self, user: Auth) -> Result<String> {
        Ok(format!("for {}", user.id))
    }
    async fn agent(&self, ctx: &Context<'_>, #[request] req: Headers) -> Result<Option<String>> {
        assert!(ctx.field().name() == "agent");
        Ok(req.get("x-agent").map(str::to_owned))
    }
    async fn broken(&self) -> Result<i64> {
        Err(Error::internal("the password is hunter2"))
    }
}

struct Mutation;

#[graphql::object]
impl Mutation {
    async fn create_article(&self, input: NewArticle) -> Result<Article> {
        let article = Article::create(&input).await?;
        live::refresh("graphql-articles");
        Ok(article)
    }
}

struct Subscription;

#[graphql::subscription]
impl Subscription {
    async fn article_count(&self, user: Option<Auth>) -> Result<impl Stream<Item = Result<i64>>> {
        let _ = user;
        Ok(live::changes("graphql-articles").then(|_| async { Article::query().count().await }))
    }
}

fn api() -> GraphQL<Query, Mutation, Subscription> {
    GraphQL::new(Query).mutation(Mutation).subscription(Subscription)
}

async fn database() -> Db {
    let db = Db::memory().await.unwrap();
    db.execute("CREATE TABLE writers (id INTEGER PRIMARY KEY, name TEXT NOT NULL, password_hash TEXT NOT NULL)", NONE).await.unwrap();
    db.execute(
        "CREATE TABLE articles (id INTEGER PRIMARY KEY, writer_id INTEGER NOT NULL, title TEXT NOT NULL, status TEXT NOT NULL, tags TEXT NOT NULL, type TEXT, created_at TEXT, updated_at TEXT)",
        NONE,
    )
    .await
    .unwrap();
    db.execute("INSERT INTO writers VALUES (1, 'Ann', 'x'), (2, 'Ben', 'y')", NONE).await.unwrap();
    db.execute(
        "INSERT INTO articles VALUES (1, 1, 'One', 'draft', '[\"a\"]', 'news', '2026-05-01T10:00:00Z', NULL), (2, 2, 'Two', 'in_review', '[]', NULL, NULL, NULL), (3, 1, 'Three', 'draft', '[]', NULL, NULL, NULL)",
        NONE,
    )
    .await
    .unwrap();
    db
}

fn app(db: Db) -> App {
    App::bare().state(db).middleware(sessions(Key::generate())).routes(|route| {
        route.graphql("/graphql", api());
        route.graphql("/small", api().max_depth(2).max_complexity(3));
        route.graphql("/locked", api()).middleware(require_auth());
    })
}

async fn ask(c: &TestClient, query: &str) -> TestResponse {
    c.post("/graphql").json(&json!({ "query": query })).send().await.assert_ok()
}

#[chyabrung::test]
async fn models_with_their_fields() {
    let c = TestClient::new(app(database().await));
    let res = ask(&c, "{ article(id: 1) { id title status tags type createdAt shout siblings(limit: 1) } stats { articles day } }").await;
    res.assert_json(json!({ "data": {
        "article": { "id": 1, "title": "One", "status": "DRAFT", "tags": ["a"], "type": "news", "createdAt": "2026-05-01T10:00:00Z", "shout": "ONE", "siblings": 1 },
        "stats": { "articles": 3, "day": "2026-05-01" },
    } }));
    let sdl = api().sdl();
    assert!(!sdl.to_lowercase().contains("password"), "{sdl}");
    assert!(sdl.contains("type Article") && sdl.contains("The full name.") && sdl.contains("shout: String!"), "{sdl}");
    assert!(!sdl.contains("GraphqlFields") && !sdl.contains("Row"), "{sdl}");
}

#[chyabrung::test]
async fn relations_take_one_query_each() {
    let c = TestClient::new(app(database().await));
    let res = ask(&c, "{ articles { title writer { name } } }").await.assert_max_queries(2);
    res.assert_json(json!({ "data": { "articles": [
        { "title": "One", "writer": { "name": "Ann" } },
        { "title": "Two", "writer": { "name": "Ben" } },
        { "title": "Three", "writer": { "name": "Ann" } },
    ] } }));
    let nested = ask(&c, "{ writers { name articles { title writer { name } } } }").await.assert_max_queries(3);
    nested.assert_json_path("data.writers.0.articles.1.writer.name", "Ann");
}

#[chyabrung::test]
async fn inputs_are_checked() {
    let c = TestClient::new(app(database().await));
    let send = |title: &str| {
        c.post("/graphql")
            .json(&json!({
                "query": "mutation($input: NewArticle!) { createArticle(input: $input) { id title status writer { name } } }",
                "variables": { "input": { "writerId": 2, "title": title, "status": "IN_REVIEW" } },
            }))
            .send()
    };
    let made = send("Four").await.assert_ok();
    made.assert_json(json!({ "data": { "createArticle": { "id": 4, "title": "Four", "status": "IN_REVIEW", "writer": { "name": "Ben" } } } }));
    let wrong = send("").await.assert_ok();
    wrong.assert_json_path("errors.0.extensions.code", "validation_failed").assert_see("title").assert_see("createArticle");
    assert_eq!(ask(&c, "{ stats { articles } }").await.json::<serde_json::Value>()["data"]["stats"]["articles"], 4);
}

#[chyabrung::test]
async fn errors_have_a_code() {
    let c = TestClient::new(app(database().await));
    let missing = ask(&c, "{ article(id: 9) { id } }").await;
    missing.assert_json_path("errors.0.extensions.code", "not_found").assert_json_path("errors.0.extensions.status", 404);
    let unknown = ask(&c, "{ article(id: 1) { titel } }").await;
    unknown.assert_see("titel");
    ask(&c, "{ broken }").await.assert_json_path("errors.0.extensions.status", 500);

    c.post("/graphql").form(&json!({ "query": "{ __typename }" })).send().await.assert_status(415);
    c.post("/graphql").json(&json!([1])).send().await.assert_status(400).assert_see("errors");
    c.post("/small").json(&json!({ "query": "{ articles { writer { name } } }" })).send().await.assert_see("nested too deep");
    c.post("/small").json(&json!({ "query": "{ articles { id title status } }" })).send().await.assert_see("too complex");
}

#[chyabrung::test]
async fn resolvers_read_the_request() {
    let c = TestClient::new(app(database().await));
    ask(&c, "{ me }").await.assert_json(json!({ "data": { "me": null } }));
    ask(&c, "{ secret }").await.assert_json_path("errors.0.extensions.code", "unauthorized");
    let query = json!({ "query": "{ me secret agent }" });
    let ann = c.post("/graphql").acting_as(Identity::new("7")).header("x-agent", "test").json(&query).send().await;
    ann.assert_json(json!({ "data": { "me": "7", "secret": "for 7", "agent": "test" } }));
    c.post("/locked").json(&query).send().await.assert_unauthorized();
    c.get("/locked").send().await.assert_unauthorized();
}

#[chyabrung::test]
async fn the_explorer_page_works() {
    let c = TestClient::new(app(database().await));
    c.get("/graphql").send().await.assert_ok().assert_see("graphiql.min.js");
    let ask = "query { __schema { types { name fields { name args { name type { kind name ofType { kind name ofType { kind name ofType { kind name ofType { kind name ofType { kind name ofType { kind name ofType { kind name } } } } } } } } } } } } }";
    let schema = c.post("/graphql").json(&json!({ "query": ask })).send().await;
    assert!(schema.json::<serde_json::Value>()["errors"].is_null(), "{}", schema.text());
}

#[tokio::test]
async fn subscriptions_over_a_websocket() {
    use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message};
    let db = database().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    // The database is chosen per request, as for tenants: the socket must keep it.
    let choose = move |req: Request, next: Next| {
        let db = db.clone();
        async move { db.scope(next(req)).await }
    };
    let server = App::bare().middleware(choose).routes(|route| {
        route.graphql("/graphql", api());
    });
    tokio::spawn(async move { server.listen(&address.to_string()).await });
    let mut socket = None;
    for _ in 0..100 {
        let mut request = format!("ws://{address}/graphql").into_client_request().unwrap();
        request.headers_mut().insert("sec-websocket-protocol", "graphql-transport-ws".parse().unwrap());
        if let Ok((s, _)) = tokio_tungstenite::connect_async(request).await {
            socket = Some(s);
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let mut socket = socket.expect("the server did not start");
    let mut say = Vec::new();
    say.push(json!({ "type": "connection_init" }));
    say.push(json!({ "type": "subscribe", "id": "1", "payload": { "query": "subscription { articleCount }" } }));
    for message in say {
        socket.send(Message::Text(message.to_string())).await.unwrap();
    }
    let ticker = tokio::spawn(async {
        loop {
            live::refresh("graphql-articles");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    });
    let count = tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(Ok(message)) = socket.next().await {
            let text = message.into_text().unwrap().to_string();
            assert!(!text.contains("error"), "{text}");
            if text.contains("next") {
                return text;
            }
        }
        panic!("the socket closed");
    })
    .await
    .unwrap();
    ticker.abort();
    assert!(count.contains(r#""articleCount":3"#), "{count}");
}
