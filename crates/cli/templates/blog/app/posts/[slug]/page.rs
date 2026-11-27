use crate::Post;
use chyabrung::prelude::*;
use chyabrung::ui::prelude::*;

pub async fn page(cx: PageContext) -> Result<impl IntoView> {
    let slug = cx.param("slug").unwrap_or_default().to_string();
    let db: Db = cx.state()?;
    let post: Post = Post::query(&db).where_("slug", slug).first_or_fail().await?;
    cx.title(post.title.clone());
    Ok(view! {
        <article>
            <h1 class="text-4xl font-extrabold">{post.title}</h1>
            <p class="mt-2 text-sm text-stone-500">{post.created_at.unwrap_or_default()}</p>
            <div class="mt-8 whitespace-pre-line leading-relaxed">{post.body}</div>
        </article>
    })
}
