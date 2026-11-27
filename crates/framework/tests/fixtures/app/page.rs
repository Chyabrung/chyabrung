use chyabrung::ui::prelude::*;

pub fn page(cx: PageContext) -> impl IntoView {
    cx.title("Home");
    view! { <h1>"Home page"</h1> }
}
