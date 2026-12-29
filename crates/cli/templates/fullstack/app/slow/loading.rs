use chyabrung::ui::prelude::*;

pub fn loading() -> impl IntoView {
    view! { <p class="animate-pulse text-stone-500">"Loading…"</p> }
}
