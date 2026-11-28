//! # {{app_name}}
//!
//! A JSON API built with Chyabrung. Where things live:
//!
//! | Path               | What goes there                                    | Create with                         |
//! |--------------------|----------------------------------------------------|-------------------------------------|
//! | `src/routes/`      | every URL: `web.rs` pages, `api.rs` the JSON API   | edit by hand                        |
//! | `src/controllers/` | handlers: read the request, return a response      | `chy make:controller PostController`|
//! | (all of the above) | a whole feature: model to test, routes mounted     | `chy make:resource Comment`         |
//! | `src/models/`      | one struct per database table                      | `chy make:model Post -m`            |
//! | `src/requests/`    | incoming data and its validation rules             | add a file by hand                  |
//! | `src/responses/`  | how models look in the API output (JSON resources)  | `chy make:response Post`            |
//! | `src/middleware/`  | code that runs before or after handlers            | `chy make:middleware EnsureAdmin`   |
//! | `migrations/`      | SQL that creates and changes tables                | `chy make:migration add_bio_to_users`|
//! | `database/seeds/`  | sample data for development                        | `chy make:seeder users`             |
//! | `public/`          | static files served at `/assets/...`               | copy files in                       |
//! | `tests/`           | automated tests (`cargo test`)                     | add a file by hand                  |
//!
//! This file wires everything together: shared state, global middleware and routes.

pub mod controllers;
pub mod middleware;
pub mod models;
pub mod requests;
pub mod responses;
pub mod routes;

use chyabrung::prelude::*;
use chyabrung::auth::has_role;
use chyabrung::maintenance::Maintenance;
use chyabrung::storage::Storage;
use std::time::Duration;

/// The migrations in `migrations/` (each file has `up` and `down`), built into
/// the app. They run when the app starts; `chy migrate`, `chy migrate:status`
/// and `chy migrate:rollback` run them too.
pub fn migrator() -> Result<Migrator> {
    Ok(chyabrung::db::migrations!())
}

/// Build the application.
pub fn app(db: Db, jwt: Jwt, cache: Cache, storage: Storage) -> App {
    // Who may do what: `require_permission("posts.update")` or `user.can("posts.update")`.
    let roles = Roles::new().role("admin", &["*"]).role("editor", &["posts.update"]).role("user", &[]);

    App::new()
        // Shared state: any handler can ask for it as an argument (`db: Db`, `cache: Cache`).
        .state(db)
        .state(jwt.clone())
        .state(cache)
        .state(storage)
        .state(roles)
        // Global middleware: runs for every request, top to bottom.
        .middleware(request_id())
        .middleware(logger())
        .middleware(secure_headers())
        .middleware(cors())
        .middleware(compression())
        .middleware(timeout(Duration::from_secs(30)))
        .middleware(authenticate().jwt(jwt)) // `Authorization: Bearer <token>` → logged-in user
        // `chy down` shows a "back soon" page to everyone except admins and
        // the bypass URL it prints; `chy up` ends it.
        .maintenance(Maintenance::new().allow(has_role("admin")).except("/assets"))
        // Files: `public/` at /assets, uploads at /storage.
        .static_files("/assets", "public")
        .static_files("/storage", "storage/public")
        .body_limit(10 * 1024 * 1024) // allow uploads up to 10 MB
        // API docs generated from the routes and the requests/ and models/ types:
        // Swagger UI at /docs, the OpenAPI spec at /openapi.json.
        .openapi(OpenApi::new("{{app_name}}", env!("CARGO_PKG_VERSION")))
        // Every URL: `src/routes/web.rs` (pages) and `src/routes/api.rs` (the JSON API).
        .routes(routes::routes)
}
