use chyabrung::ui::prelude::*;

pub fn layout(children: AnyView) -> impl IntoView {
    view! {
        <div class="min-h-screen bg-white text-stone-900">
            <header class="mx-auto flex max-w-2xl items-center justify-between px-6 py-8">
                <a href="/" class="text-xl font-bold">"🥁 {{app_name}}"</a>
                <nav class="flex gap-4 text-stone-600">
                    <a href="/about">"About"</a>
                    <a href="/posts/new">"Write"</a>
                </nav>
            </header>
            <main class="mx-auto max-w-2xl px-6 pb-16">{children}</main>
        </div>
    }
}
