use crate::components::Counter;
use chyabrung::ui::prelude::*;

pub fn page(cx: PageContext) -> impl IntoView {
    cx.title("About");
    cx.meta_tag("description", "A fullstack Rust app built with Chyabrung");
    view! {
        <h1 class="mb-4 text-3xl font-bold">"About"</h1>
        <p class="mb-6 text-stone-600">
            "This page is rendered on the server. The counter below is an island: "
            "it hydrates in the browser and updates with signals."
        </p>
        <Counter initial=3 />
    }
}
