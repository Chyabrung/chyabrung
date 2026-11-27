use chyabrung::ui::prelude::*;

pub fn error(err: PageError) -> impl IntoView {
    view! {
        <div class="py-16 text-center">
            <h1 class="text-5xl font-bold">{err.status}</h1>
            <p class="mt-4 text-stone-600">{err.message}</p>
        </div>
    }
}
