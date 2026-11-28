//! # Web routes: pages people open in a browser
//!
//! Pages come from the `app/` folder: `app/page.rs` is `/`,
//! `app/posts/[slug]/page.rs` is `/posts/:slug`, and so on. Add a page by
//! adding a folder with a `page.rs`. Form handlers (`POST`) go here too.
//! JSON endpoints belong in `api.rs`.

use chyabrung::prelude::*;

/// The pages in `app/`, found when the app is compiled.
mod pages {
    chyabrung::ui::file_routes!();
}

/// Add the browser pages and form handlers to the app.
pub fn register(app: App) -> App {
    let pages = pages::pages().document(Document::new().title("{{app_name}}").title_template("%s · {{app_name}}"));
    app.post("/posts", crate::create_post) // the "new post" form in app/posts/new/page.rs
        .pages(pages)
}

/// Paths to pre-render with `chy build --static`.
pub fn static_paths() -> Vec<String> {
    pages::pages().static_paths()
}
