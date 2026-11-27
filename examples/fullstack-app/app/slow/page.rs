use chyabrung::prelude::*;
use chyabrung::ui::prelude::*;

/// Takes a while: the layout and `loading.rs` stream immediately.
pub async fn page(cx: PageContext) -> Result<impl IntoView> {
    cx.title("Streaming");
    tokio::time::sleep(std::time::Duration::from_millis(800)).await;
    Ok(view! { <h1 class="text-3xl font-bold">"Loaded after 800ms 🎉"</h1> })
}
