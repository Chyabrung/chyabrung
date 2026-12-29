use crate::components::{TodoAdder, TodoToggle};
use crate::Todo;
use chyabrung::prelude::*;
use chyabrung::ui::prelude::*;

/// Home: todos loaded from the database on the server.
pub async fn page(cx: PageContext) -> Result<impl IntoView> {
    cx.title("Todos");
    let db: Db = cx.state()?;
    let todos: Vec<Todo> = db.table("todos").order_by_desc("id").get().await?;
    let form = cx.form();
    let success = cx.extension::<Session>().and_then(|s| s.get_flash::<String>("success"));
    let count = todos.len();

    Ok(view! {
        <h1 class="mb-6 text-3xl font-bold">"Todos " <span class="text-stone-400">{format!("({count})")}</span></h1>
        {success.map(|m| view! { <p class="mb-4 rounded bg-green-100 px-4 py-2 text-green-800">{m}</p> })}
        {form.error("title").map(|m| view! { <p class="mb-4 rounded bg-red-100 px-4 py-2 text-red-800">{m}</p> })}

        <form method="post" action="/todos" class="mb-6 flex gap-2">
            {form.csrf()}
            <input name="title" value=form.old("title") class="flex-1 rounded border border-stone-300 px-3 py-2" placeholder="Classic form (works without JS)" />
            <button class="rounded bg-stone-800 px-4 py-2 text-white">"Save"</button>
        </form>

        <div class="mb-8"><TodoAdder /></div>

        <ul class="divide-y divide-stone-200 rounded border border-stone-200 bg-white">
            {todos.into_iter().map(|t| view! {
                <li class="flex items-center gap-3 px-4 py-3">
                    <TodoToggle id=t.id done=t.done />
                    <a href=format!("/todos/{}", t.id) class="hover:underline">{t.title.clone()}</a>
                </li>
            }).collect::<Vec<_>>()}
        </ul>
    })
}
