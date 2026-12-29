use crate::Todo;
use chyabrung::prelude::*;
use chyabrung::ui::prelude::*;

pub async fn page(cx: PageContext) -> Result<impl IntoView> {
    let id: i64 = cx.params()?;
    let db: Db = cx.state()?;
    let todo: Todo = db.table("todos").find(id).await?;
    cx.title(todo.title.clone());
    Ok(view! {
        <a href="/" class="text-sm text-stone-500">"← back"</a>
        <h1 class="mt-2 text-3xl font-bold">{todo.title}</h1>
        <p class="mt-2">{if todo.done { "✅ Done" } else { "⏳ Open" }}</p>
    })
}
