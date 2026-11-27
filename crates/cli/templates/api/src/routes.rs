//! # Routes: every URL of the app, in one place
//!
//! Start here. Each line connects an HTTP method and a path to a handler in
//! `src/controllers/`. Groups share a URL prefix and middleware.
//!
//! - `:id` in a path is a parameter, read in the handler with `Path(id)`.
//! - Run `cargo run` or `chy dev` and open http://127.0.0.1:2007 to see the welcome page.

use crate::controllers::{auth_controller, post_controller, realtime_controller, stats_controller, upload_controller};
use chyabrung::prelude::*;
use std::time::Duration;

/// Add all routes to the app.
pub fn register(app: App) -> App {
    app.get("/", welcome) // the welcome page: replace it with your own handler
        .get("/ws", realtime_controller::socket)
        .group("/api", |r| {
            r.group("/auth", |r| {
                r.middleware(rate_limit(20, Duration::from_secs(60))) // slow down password guessing
                    .post("/register", auth_controller::register)
                    .post("/login", auth_controller::login)
            })
            .get("/me", auth_controller::me)
            .get("/posts", post_controller::index)
            .post("/posts", post_controller::store)
            .get("/posts/:id", post_controller::show)
            .name("posts.show")
            .put("/posts/:id", post_controller::update)
            .delete("/posts/:id", post_controller::destroy)
            .get("/stats", stats_controller::index)
            .post("/upload", upload_controller::store)
            .get("/events", realtime_controller::events)
        })
}
