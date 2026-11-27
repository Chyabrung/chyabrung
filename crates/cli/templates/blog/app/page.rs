use crate::Post;
use chyabrung::prelude::*;
use chyabrung::ui::prelude::*;

pub async fn page(cx: PageContext) -> Result<impl IntoView> {
    cx.title("Home");
    let db: Db = cx.state()?;
    let posts = Post::query(&db).order_by_desc("id").get().await?;
    let list = if posts.is_empty() {
        view! { <p class="text-stone-500">"No posts yet. Run `chy db:seed` or write one!"</p> }.into_any()
    } else {
        view! {
            <ul class="space-y-6">
                {posts
                    .into_iter()
                    .map(|p| view! {
                        <li>
                            <a href=format!("/posts/{}", p.slug) class="text-2xl font-semibold hover:underline">{p.title}</a>
                            <p class="text-sm text-stone-500">{p.created_at.unwrap_or_default()}</p>
                        </li>
                    })
                    .collect::<Vec<_>>()}
            </ul>
        }
        .into_any()
    };
    Ok(view! {
        <h1 class="mb-8 text-4xl font-extrabold">"Latest posts"</h1>
        {list}
    })
}
