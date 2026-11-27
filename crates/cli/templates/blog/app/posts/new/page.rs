use chyabrung::prelude::*;
use chyabrung::ui::prelude::*;

pub fn page(cx: PageContext) -> impl IntoView {
    cx.title("Write a post");
    let token = cx.extension::<CsrfToken>().map(|t| t.0).unwrap_or_default();
    let error = cx.extension::<Session>().and_then(|s| s.get_flash::<String>("error"));
    view! {
        <h1 class="mb-6 text-3xl font-bold">"Write a post"</h1>
        {error.map(|e| view! { <p class="mb-4 rounded bg-red-100 px-4 py-2 text-red-800">{e}</p> })}
        <form method="post" action="/posts" class="space-y-4">
            <input type="hidden" name="_token" value=token />
            <input name="title" placeholder="Title" class="w-full rounded border px-3 py-2" />
            <textarea name="body" rows="10" placeholder="Write something…" class="w-full rounded border px-3 py-2"></textarea>
            <button class="rounded bg-stone-900 px-4 py-2 text-white">"Publish"</button>
        </form>
    }
}
