use chyabrung::ui::prelude::*;

pub fn not_found() -> impl IntoView {
    view! {
        <div class="py-16 text-center">
            <h1 class="text-6xl font-bold">"404"</h1>
            <p class="mt-4 text-stone-600">"This page wandered off the trail."</p>
        </div>
    }
}
