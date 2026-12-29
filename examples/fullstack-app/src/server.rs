//! Server-side setup: routes, migrations and middleware.

use chyabrung::prelude::*;

mod routes {
    chyabrung::ui::file_routes!();
}

/// Migrations: the files in `migrations/`.
pub fn migrator() -> Migrator {
    chyabrung::db::migrations!()
}

#[derive(Deserialize, Validate)]
struct NewTodo {
    #[validate(required, max = 200, message = "Please enter a title")]
    title: String,
}

/// Classic HTML form handler (works without JavaScript).
async fn create_todo(db: Db, session: Session, input: NewTodo) -> Result<Redirect> {
    db.table("todos").insert(&json!({ "title": input.title.trim(), "done": false })).await?;
    session.flash("success", "Todo added")?;
    Ok(Redirect::to("/"))
}

/// Build the app.
pub fn app(db: Db, key: Key) -> App {
    let pages = routes::pages().document(Document::new().title("Chyabrung Todos").title_template("%s · Chyabrung Todos"));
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

/// The static paths of the site (for `--export`).
pub fn static_paths() -> Vec<String> {
    routes::pages().static_paths()
}
