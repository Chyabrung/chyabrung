use chyabrung::prelude::*;

mod routes {
    chyabrung::ui::file_routes!();
}

pub fn migrator() -> Migrator {
    chyabrung::db::migrations!()
}

#[derive(Deserialize, Validate)]
struct NewTodo {
    #[validate(required, max = 200, message = "Please enter a title")]
    title: String,
}

async fn create_todo(db: Db, session: Session, input: NewTodo) -> Result<Redirect> {
    db.table("todos").insert(&json!({ "title": input.title.trim(), "done": false })).await?;
    session.flash("success", "Todo added")?;
    Ok(Redirect::to("/"))
}

pub fn app(db: Db, key: Key) -> App {
    let pages = routes::pages().document(Document::new().title("{{app_name}}").title_template("%s · {{app_name}}"));
    App::new()
        .state(db)
        .middleware(request_id())
        .middleware(logger())
        .middleware(compression())
        .middleware(secure_headers())
        .middleware(sessions(key))
        .middleware(csrf())
        .routes(|route| {
            route.post("/todos", create_todo);
        })
        .static_files("/assets", "public")
        .pages(pages)
}

pub fn static_paths() -> Vec<String> {
    routes::pages().static_paths()
}
