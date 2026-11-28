//! Server-side setup: routes, migrations and middleware.

use chyabrung::prelude::*;
use std::collections::HashMap;

mod routes {
    chyabrung::ui::file_routes!();
}

/// Migrations: the files in `migrations/`.
pub fn migrator() -> Migrator {
    chyabrung::db::migrations!()
}

/// Classic HTML form handler (works without JavaScript).
async fn create_todo(db: Db, session: Session, Form(form): Form<HashMap<String, String>>) -> Result<Redirect> {
    let title = form.get("title").map(|t| t.trim().to_string()).unwrap_or_default();
    if title.is_empty() {
        session.flash("error", "Please enter a title")?;
    } else {
        db.table("todos").insert(&json!({ "title": title, "done": false })).await?;
        session.flash("success", "Todo added")?;
    }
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
