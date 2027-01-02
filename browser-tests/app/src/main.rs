//! The app the browser tests open. It keeps everything in memory, and every
//! test uses its own room (`/{room}/...`), so tests can run at the same time.

use chyabrung::prelude::*;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::broadcast;

/// What `chy make:passkeys` adds to an app.
#[path = "../../../crates/cli/assets/passkeys/passkeys.rs"]
mod passkeys;

#[path = "../../../crates/cli/assets/migrations/passkeys.rs"]
mod passkey_tables;

#[derive(Clone)]
struct Rooms {
    todos: Arc<Mutex<HashMap<String, Vec<String>>>>,
    versions: Arc<Mutex<HashMap<String, u32>>>,
    /// What `chy dev` does after a change: tell the browser.
    reload: broadcast::Sender<()>,
}

impl Rooms {
    fn todos(&self, room: &str) -> Vec<String> {
        self.todos.lock().unwrap().entry(room.into()).or_insert_with(|| vec!["Milk".into(), "Bread".into()]).clone()
    }
    fn version(&self, room: &str) -> u32 {
        *self.versions.lock().unwrap().entry(room.into()).or_insert(1)
    }
}

#[derive(Deserialize)]
struct Search {
    #[serde(default)]
    q: String,
}

async fn todos(Path(room): Path<String>, Query(search): Query<Search>, State(rooms): State<Rooms>) -> View {
    let q = search.q;
    let todos: Vec<String> = rooms.todos(&room).into_iter().filter(|t| t.to_lowercase().contains(&q.to_lowercase())).collect();
    view("todos", data! { room, todos, q })
}

#[derive(Deserialize, Validate)]
struct NewTodo {
    #[validate(required, message = "Please enter a title")]
    title: String,
}

async fn store(Path(room): Path<String>, State(rooms): State<Rooms>, session: Session, input: NewTodo) -> Result<Redirect> {
    rooms.todos(&room);
    rooms.todos.lock().unwrap().entry(room.clone()).or_default().push(input.title);
    live::refresh(&room);
    session.toast("Todo added")?;
    Ok(Redirect::to(format!("/{room}/todos")))
}

async fn say(Path(room): Path<String>) -> Result<&'static str> {
    live::append(&room, view("row", data! { title: "From the server" }))?;
    live::toast(&room, "Something happened");
    Ok("ok")
}

#[derive(Deserialize)]
struct Page {
    #[serde(default = "first")]
    page: usize,
}

fn first() -> usize {
    1
}

async fn list(Path(room): Path<String>, Query(page): Query<Page>) -> View {
    let items: Vec<usize> = (1..=20).map(|i| (page.page - 1) * 20 + i).collect();
    view("list", data! { room, items, page: json!({ "current_page": page.page, "last_page": 3 }) })
}

async fn stream(Path(room): Path<String>) -> View {
    let part = |ms: u64, text: &'static str| async move {
        tokio::time::sleep(Duration::from_millis(ms)).await;
        Ok(view("part", data! { text }))
    };
    view("stream", data! { room }).later("slow", part(900, "Slow part")).later("quick", part(150, "Quick part")).later("broken", async {
        Err(Error::internal("This part fails on purpose"))
    })
}

async fn change(Path(room): Path<String>, State(rooms): State<Rooms>) -> &'static str {
    rooms.version(&room);
    *rooms.versions.lock().unwrap().entry(room).or_default() += 1;
    let _ = rooms.reload.send(());
    "ok"
}

async fn reloads(State(rooms): State<Rooms>) -> Sse {
    let mut changes = rooms.reload.subscribe();
    Sse::channel(move |events| async move {
        while changes.recv().await.is_ok() {
            events.send("reload").await?;
        }
        Ok(())
    })
}

/// What a visitor could send as the address to go to next.
const SCRIPT: &str = "javascript:void(window.ran=true)";

#[live]
#[derive(Validate)]
struct Board {
    room: String,
    count: i64,
    #[validate(required, message = "Please enter a title")]
    title: String,
    search: String,
    done: bool,
}

#[live]
impl Board {
    async fn mount(&mut self, Path(room): Path<String>) {
        self.room = room;
    }

    async fn add(&mut self, n: i64) {
        self.count += n;
    }

    async fn slow(&mut self) {
        tokio::time::sleep(Duration::from_millis(700)).await;
        self.count = 100;
    }

    async fn fail(&mut self) -> Result<()> {
        self.count = 50;
        Err(Error::conflict("Not this one"))
    }

    async fn leave(&self) -> Redirect {
        Redirect::to(format!("/{}/todos", self.room))
    }

    async fn run_script(&self) -> Redirect {
        Redirect::to(SCRIPT)
    }

    async fn save(&mut self, State(rooms): State<Rooms>) -> Result<()> {
        self.validate()?;
        rooms.todos(&self.room);
        rooms
            .todos
            .lock()
            .unwrap()
            .entry(self.room.clone())
            .or_default()
            .push(std::mem::take(&mut self.title));
        live::refresh(&self.room);
        Ok(())
    }

    async fn remove(&mut self, todo: String, State(rooms): State<Rooms>) {
        rooms.todos(&self.room);
        rooms
            .todos
            .lock()
            .unwrap()
            .entry(self.room.clone())
            .or_default()
            .retain(|t| *t != todo);
    }

    async fn render(&self, State(rooms): State<Rooms>) -> View {
        let all = rooms.todos(&self.room);
        let total = all.len();
        let search = self.search.to_lowercase();
        let todos: Vec<String> = all
            .into_iter()
            .filter(|t| t.to_lowercase().contains(&search))
            .collect();
        view("board", data! { todos, total })
    }
}

async fn polled(Path(room): Path<String>, State(rooms): State<Rooms>) -> View {
    let total = rooms.todos(&room).len();
    view("polled", data! { room, total })
}

/// The password login of a user with the name of the room.
async fn enter(Path(room): Path<String>, session: Session) -> Result<Redirect> {
    session.login(&Identity::new(&room).with_name(&room))?;
    Ok(Redirect::to("/settings/passkeys"))
}

async fn who(user: Option<Auth>, session: Session) -> String {
    let id = user.map(|u| u.id.clone()).unwrap_or_else(|| "nobody".into());
    session.logout();
    id
}

fn routes(route: &mut Route) {
    route.get("/{room}/enter", enter);
    route.get("/who", who);
    route.live("/{room}/board", Board);
    route.get("/{room}/polled", polled);
    route.get("/{room}/react", |Path(room): Path<String>, State(rooms): State<Rooms>| async move {
        let total = rooms.todos(&room).len();
        view("react", data! { room, total })
    });
    route.get("/health", || async { "ok" });
    route.get("/reloads", reloads);
    route.get("/{room}/todos", todos);
    route.post("/{room}/todos", store);
    route.get("/{room}/say", say);
    route.get("/{room}/script", || async { Redirect::to(SCRIPT) });
    route.get("/{room}/loop", |Path(room): Path<String>| async move { Redirect::to(format!("/{room}/loop")) });
    route.get("/{room}/live", |Path(room): Path<String>| async move { live::listen(&room) });
    route.get("/{room}/list", list);
    route.get("/{room}/stream", stream);
    route.get("/{room}/part", || async { view("part", data! { text: "Lazy part" }) });
    route.get("/{room}/page/{name}", |Path((room, name)): Path<(String, String)>| async move { view(&name, data! { room }) });
    route.get("/{room}/hot", |Path(room): Path<String>, State(rooms): State<Rooms>| async move {
        let version = rooms.version(&room);
        view("hot", data! { room, version })
    });
    route.get("/{room}/change", change);
}

#[tokio::main]
async fn main() {
    let key = Key::from_env().expect("a key");
    let rooms = Rooms { todos: Arc::default(), versions: Arc::default(), reload: broadcast::channel(16).0 };
    let db = Db::memory().await.expect("a database");
    Migrator::new().add("001_passkeys", passkey_tables::up, passkey_tables::down).run(&db).await.expect("the tables of passkeys");
    App::new()
        .state(rooms)
        .state(db)
        .middleware(sessions(key))
        .middleware(csrf())
        .static_files("/assets", "public")
        .routes(routes)
        .routes(passkeys::routes)
        .serve()
        .await;
}
