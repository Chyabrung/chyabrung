//! Controllers the simple way: models from the URL, input types,
//! services as arguments, and plain return values.

use chyabrung::prelude::*;
use chyabrung_testing::TestClient;

#[derive(Debug, Clone, Serialize, Deserialize, Model)]
pub struct Note {
    pub id: i64,
    pub body: String,
}

#[derive(Debug, Serialize, Deserialize, Validate)]
pub struct NoteRequest {
    #[validate(required, max = 100)]
    pub body: String,
}

#[derive(Debug, Deserialize, Validate)]
pub struct SearchQuery {
    #[validate(required)]
    pub q: String,
}

pub struct NoteController;

#[controller]
impl NoteController {
    /// Every note.
    async fn index() -> Result<Vec<Note>> {
        Note::query().order_by("id").get().await
    }

    /// One note.
    async fn show(note: Note) -> Note {
        note
    }

    /// Create a note.
    async fn store(input: NoteRequest) -> Result<Created<Note>> {
        Ok(Created(Note::create(&input).await?))
    }

    /// Change a note.
    async fn update(mut note: Note, input: NoteRequest) -> Result<Note> {
        note.body = input.body;
        note.save().await?;
        Ok(note)
    }

    /// Delete a note.
    async fn destroy(note: Note) -> Result<NoContent> {
        note.delete().await?;
        Ok(NoContent)
    }

    /// Notes containing a word (`?q=...`).
    async fn search(db: Db, input: SearchQuery) -> Result<Json<Vec<String>>> {
        let bodies = db.table("notes").where_like("body", format!("%{}%", input.q)).pluck::<String>("body").await?;
        Ok(Json(bodies))
    }

    /// How many notes there are, cached.
    async fn count(cache: Cache) -> Result<String> {
        let n: i64 = cache.remember("notes", None, || async { Note::query().count().await }).await?;
        Ok(n.to_string())
    }
}

fn routes(route: &mut Route) {
    route.get("/notes/search", NoteController::search);
    route.get("/notes/count", NoteController::count);
    route.resource("/notes", NoteController);
}

async fn app() -> App {
    let db = Db::memory().await.unwrap();
    db.execute("CREATE TABLE notes (id INTEGER PRIMARY KEY AUTOINCREMENT, body TEXT NOT NULL)", Vec::<Value>::new())
        .await
        .unwrap();
    App::bare().state(db).state(Cache::memory()).routes(routes)
}

#[tokio::test]
async fn simple_controllers() {
    let c = TestClient::new(app().await);
    c.post("/notes").json(&json!({"body": "hello world"})).send().await.assert_status(201).assert_json_path("id", 1);
    // Forms work too, and the same input type is validated either way.
    c.post("/notes").form(&[("body", "second note")]).send().await.assert_status(201);
    c.post("/notes").json(&json!({"body": ""})).send().await.assert_invalid("body");

    c.get("/notes").send().await.assert_ok().assert_json_path("1.body", "second note");
    c.get("/notes/1").send().await.assert_ok().assert_json_path("body", "hello world");
    c.get("/notes/99").send().await.assert_not_found();
    c.get("/notes/abc").send().await.assert_not_found();

    c.put("/notes/1").json(&json!({"body": "changed"})).send().await.assert_ok().assert_json_path("body", "changed");
    c.get("/notes/search?q=chan").send().await.assert_ok().assert_json(json!(["changed"]));
    c.get("/notes/search").send().await.assert_invalid("q");
    c.get("/notes/count").send().await.assert_ok().assert_see("2");

    c.delete("/notes/2").send().await.assert_status(204);
    c.get("/notes/2").send().await.assert_not_found();
}

#[tokio::test]
async fn simple_controllers_are_documented() {
    let spec = app().await.openapi_spec(&OpenApi::new("T", "1"));
    let paths = &spec["paths"];
    let store = &paths["/notes"]["post"];
    assert_eq!(store["requestBody"]["content"]["application/json"]["schema"]["$ref"], "#/components/schemas/NoteRequest");
    assert!(store["responses"]["201"]["content"]["application/json"].is_object(), "Created<Note> is a 201 with a body");
    assert!(store["responses"]["422"].is_object(), "input types are validated");
    assert_eq!(paths["/notes"]["get"]["responses"]["200"]["content"]["application/json"]["schema"]["type"], "array");
    let show = &paths["/notes/{id}"]["get"];
    assert_eq!(show["parameters"][0]["name"], "id");
    assert_eq!(show["parameters"][0]["schema"]["type"], "integer");
    assert_eq!(show["responses"]["200"]["content"]["application/json"]["schema"]["$ref"], "#/components/schemas/Note");
    assert!(paths["/notes/{id}"]["delete"]["responses"]["204"].is_object());
    let search = &paths["/notes/search"]["get"];
    assert_eq!(search["parameters"][0]["name"], "q");
    assert_eq!(search["parameters"][0]["in"], "query");
}
