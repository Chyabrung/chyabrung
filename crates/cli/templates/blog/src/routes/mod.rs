//! # Routes: every URL of the app
//!
//! | File     | What goes there                                              |
//! |----------|--------------------------------------------------------------|
//! | `web.rs` | pages for browsers: the `app/` pages and form handlers       |
//! | `api.rs` | the JSON API under `/api`                                    |
//!
//! `chy routes` lists every route of the app.

use chyabrung::prelude::*;

mod api;
mod web;

pub use web::static_paths;

/// Add all routes to the app: the API, then the web pages (last, so their
/// "not found" page answers every other URL).
pub fn register(app: App) -> App {
    let app = api::register(app);
    web::register(app)
}
