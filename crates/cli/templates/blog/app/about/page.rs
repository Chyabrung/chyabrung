use chyabrung::ui::prelude::*;

pub fn page(cx: PageContext) -> impl IntoView {
    cx.title("About");
    view! {
        <h1 class="mb-4 text-3xl font-bold">"About"</h1>
        <p>"This blog is built with Chyabrung — Rust from the database to the browser."</p>
    }
}
