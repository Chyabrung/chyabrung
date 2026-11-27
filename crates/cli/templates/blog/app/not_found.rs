use chyabrung::ui::prelude::*;

pub fn not_found() -> impl IntoView {
    view! { <h1 class="py-16 text-center text-3xl font-bold">"404 · Page not found"</h1> }
}
