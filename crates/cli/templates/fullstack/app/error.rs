use chyabrung::ui::prelude::*;

pub fn error(err: PageError) -> impl IntoView {
    view! {
        <div class="py-16 text-center">
            <h1 class="text-6xl font-bold text-red-700">{err.status}</h1>
            <p class="mt-4 text-stone-600">{err.message}</p>
            <a href="/" class="mt-6 inline-block underline">"Go home"</a>
        </div>
    }
}
