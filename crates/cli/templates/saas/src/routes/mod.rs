//! # Routes: every URL of the app
//!
//! | File     | What goes there                                         | URLs       |
//! |----------|---------------------------------------------------------|------------|
//! | `web.rs` | pages for browsers (the landing page)                   | `/...`     |
//! | `api.rs` | the JSON API: signup, login and the workspace routes    | `/api/...` |
//!
//! The handlers live in `src/lib.rs`. `chy routes` lists every route.

use chyabrung::prelude::*;

mod api;
mod web;

/// Every route of the app: the API under `/api`, then the web pages.
pub fn routes(route: &mut Route) {
    route.prefix("/api").group(api::routes);
    web::routes(route);
}
