//! Server functions: run on the server, callable from islands in the browser.
//! Server-only types are referenced inside the bodies so this module also
//! compiles for wasm32 (where the bodies are replaced by HTTP calls).

use crate::Todo;
use chyabrung::prelude::*;

/// Add a todo.
#[server]
pub async fn add_todo(title: String) -> Result<Todo, ServerFnError> {
    let title = title.trim().to_string();
    if title.is_empty() {
        return Err(ServerFnError::with_status(422, "Please enter a title"));
    }
    let db: chyabrung::db::Db = chyabrung::ui::server_fn::state()?;
    let id = db.table("todos").insert_get_id(&json!({ "title": title, "done": false })).await?;
    Ok(db.table("todos").find(id).await?)
}

/// Toggle a todo's done flag.
#[server]
pub async fn toggle_todo(id: i64) -> Result<Todo, ServerFnError> {
    let db: chyabrung::db::Db = chyabrung::ui::server_fn::state()?;
    let todo: Todo = db.table("todos").find(id).await?;
    db.table("todos").where_("id", id).update(&json!({ "done": !todo.done })).await?;
    Ok(db.table("todos").find(id).await?)
}

/// Count open todos.
#[server]
pub async fn open_count() -> Result<i64, ServerFnError> {
    let db: chyabrung::db::Db = chyabrung::ui::server_fn::state()?;
    Ok(db.table("todos").where_("done", false).count().await?)
}
