//! # Routes: every URL of the app
//!
//! | File     | What goes there                                                 |
//! |----------|-----------------------------------------------------------------|
//! | `web.rs` | pages for browsers (the landing page)                           |
//! | `api.rs` | the JSON API: signup, login and the workspace (tenant) routes   |
//!
//! The handlers live in `src/lib.rs`. `chy routes` lists every route.

use chyabrung::prelude::*;

mod api;
mod web;

/// Add all routes to the app: the API, then the web pages.
pub fn register(app: App, db: Db) -> App {
    let app = api::register(app, db);
    web::register(app)
}
