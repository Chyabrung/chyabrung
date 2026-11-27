//! Islands: interactive components hydrated in the browser.

use crate::api::{add_todo, toggle_todo};
use leptos::prelude::*;

/// A counter with signals.
#[island]
pub fn Counter(initial: i32) -> impl IntoView {
    let (count, set_count) = signal(initial);
    view! {
        <div class="flex items-center gap-3">
            <button class="rounded bg-stone-200 px-3 py-1" on:click=move |_| set_count.update(|c| *c -= 1)>"−"</button>
            <span class="w-10 text-center font-mono text-xl">{move || count.get()}</span>
            <button class="rounded bg-stone-200 px-3 py-1" on:click=move |_| set_count.update(|c| *c += 1)>"+"</button>
        </div>
    }
}

/// Adds a todo through the `add_todo` server function, without a page reload.
#[island]
pub fn TodoAdder() -> impl IntoView {
    let (title, set_title) = signal(String::new());
    let (status, set_status) = signal(String::new());
    let submit = move |_| {
        let t = title.get();
        leptos::task::spawn_local(async move {
            match add_todo(t).await {
                Ok(todo) => {
                    set_title.set(String::new());
                    set_status.set(format!("Added “{}” (#{}) — refresh to see it in the list", todo.title, todo.id));
                }
                Err(e) => set_status.set(e.message),
            }
        });
    };
    view! {
        <div class="space-y-2">
            <div class="flex gap-2">
                <input
                    class="flex-1 rounded border border-stone-300 px-3 py-2"
                    placeholder="What needs doing? (island + server function)"
                    prop:value=move || title.get()
                    on:input=move |ev| set_title.set(event_target_value(&ev))
                />
                <button class="rounded bg-red-700 px-4 py-2 text-white" on:click=submit>"Add"</button>
            </div>
            <p class="text-sm text-stone-500">{move || status.get()}</p>
        </div>
    }
}

/// A checkbox that toggles a todo via a server function.
#[island]
pub fn TodoToggle(id: i64, done: bool) -> impl IntoView {
    let (checked, set_checked) = signal(done);
    let toggle = move |_| {
        leptos::task::spawn_local(async move {
            if let Ok(t) = toggle_todo(id).await {
                set_checked.set(t.done);
            }
        });
    };
    view! { <input type="checkbox" class="h-4 w-4" prop:checked=move || checked.get() on:change=toggle /> }
}
