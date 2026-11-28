//! # API routes: the JSON API
//!
//! Everything a mobile app, a single-page app or another service calls.
//! Every URL here starts with `/api` (see `mod.rs`): `route.get("/me", ...)`
//! answers `GET /api/me`. Browser pages belong in `web.rs`.

use crate::controllers::*;
use chyabrung::prelude::*;
use std::time::Duration;

/// The API routes, all under `/api`.
pub fn routes(route: &mut Route) {
    // Slow down password guessing: 20 tries a minute per IP. Behind a
    // reverse proxy (Nginx, a load balancer) add `.trust_proxy(true)`,
    // or every visitor shares the proxy's IP and one limit.
    route.prefix("/auth").middleware(rate_limit(20, Duration::from_secs(60))).group(|route| {
        route.post("/register", AuthController::register);
        route.post("/login", AuthController::login);
    });
    route.get("/me", AuthController::me);

    // GET /api/posts, POST /api/posts, GET|PUT|PATCH|DELETE /api/posts/{id}
    route.resource("/posts", PostController);

    route.get("/stats", StatsController::index);
    route.post("/upload", UploadController::store);
    route.get("/events", RealtimeController::events);

    // chy:resources (`chy make:resource` adds new resources above this line)
}
