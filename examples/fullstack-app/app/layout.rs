use chyabrung::ui::prelude::*;

pub fn layout(children: AnyView) -> impl IntoView {
    view! {
        <div class="min-h-screen bg-stone-50 text-stone-900">
            <header class="border-b border-stone-200 bg-white">
                <nav class="mx-auto flex max-w-3xl items-center gap-6 px-6 py-4">
                    <a href="/" class="text-lg font-bold">"🥁 Chyabrung Todos"</a>
                    <a href="/about" class="text-stone-600 hover:text-stone-900">"About"</a>
                    <a href="/slow" class="text-stone-600 hover:text-stone-900">"Streaming demo"</a>
                </nav>
            </header>
            <main class="mx-auto max-w-3xl px-6 py-10">{children}</main>
        </div>
    }
}
