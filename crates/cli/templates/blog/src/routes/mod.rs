//! # Routes: every URL of the app
//!
//! | File     | What goes there                                         | URLs       |
//! |----------|---------------------------------------------------------|------------|
//! | `web.rs` | pages for browsers: the `app/` pages and form handlers  | `/...`     |
//! | `api.rs` | the JSON API                                            | `/api/...` |
//!
//! `chy routes` lists every route of the app.

use chyabrung::prelude::*;

mod api;
mod web;

pub use web::{pages, static_paths};

/// Every route of the app: the API under `/api`, then the web routes.
/// The `app/` pages are added after these, in `src/lib.rs`.
pub fn routes(route: &mut Route) {
    route.prefix("/api").group(api::routes);
    web::routes(route);
}
