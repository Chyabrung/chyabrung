//! # Web routes: pages people open in a browser
//!
//! Pages come from the `app/` folder: `app/page.rs` is `/`,
//! `app/posts/[slug]/page.rs` is `/posts/{slug}`, and so on. Add a page by
//! adding a folder with a `page.rs`. Form handlers (`POST`) go in `routes`
//! below. JSON endpoints belong in `api.rs`.

use chyabrung::prelude::*;
use chyabrung::ui::Pages;

/// The pages in `app/`, found when the app is compiled.
mod app_pages {
    chyabrung::ui::file_routes!();
}

/// Form handlers and other browser routes.
pub fn routes(route: &mut Route) {
    route.post("/posts", crate::create_post); // the "new post" form in app/posts/new/page.rs
}

/// The `app/` pages, inside the site's HTML document.
pub fn pages() -> Pages {
    app_pages::pages().document(Document::new().title("{{app_name}}").title_template("%s · {{app_name}}"))
}

/// Paths to pre-render with `chy build --static`.
pub fn static_paths() -> Vec<String> {
    app_pages::pages().static_paths()
}
