use chyabrung::ui::prelude::*;

pub fn page(cx: PageContext) -> impl IntoView {
    cx.title("Write a post");
    let form = cx.form();
    view! {
        <h1 class="mb-6 text-3xl font-bold">"Write a post"</h1>
        <form method="post" action="/posts" class="space-y-4">
            {form.csrf()}
            <input name="title" value=form.old("title") placeholder="Title" class="w-full rounded border px-3 py-2" />
            <p class="text-sm text-red-700">{form.error("title")}</p>
            <textarea name="body" rows="10" placeholder="Write something…" class="w-full rounded border px-3 py-2">{form.old("body")}</textarea>
            <p class="text-sm text-red-700">{form.error("body")}</p>
            <button class="rounded bg-stone-900 px-4 py-2 text-white">"Publish"</button>
        </form>
    }
}
