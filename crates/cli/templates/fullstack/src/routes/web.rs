use crate::Todo;
use chyabrung::prelude::*;

pub fn routes(route: &mut Route) {
    route.get("/", index).name("todos.index");
    route.post("/todos", store).name("todos.store");
    route.get("/todos/{id}", show).name("todos.show");
    route.view("/about", "about").name("about");
}

async fn index() -> Result<View> {
    let todos = Todo::query().order_by_desc("id").get().await?;
    Ok(view("todos.index", data! { todos }))
}

async fn show(Path(id): Path<i64>) -> Result<View> {
    let todo = Todo::find(id).await?;
    Ok(view("todos.show", data! { todo }))
}

#[derive(Deserialize, Validate)]
struct NewTodo {
    #[validate(required, max = 200, message = "Please enter a title")]
    title: String,
}

async fn store(session: Session, input: NewTodo) -> Result<Redirect> {
    Todo::create(&json!({ "title": input.title.trim(), "done": false })).await?;
    session.flash("status", "Todo added")?;
    Ok(Redirect::to("/"))
}

pub fn static_paths() -> Vec<String> {
    ["/", "/about"].map(String::from).to_vec()
}
