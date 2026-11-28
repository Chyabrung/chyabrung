//! Equivalent apps in Chyabrung and Axum for fair comparisons.

use serde::Serialize;

/// The JSON payload used by both frameworks.
#[derive(Serialize)]
pub struct Message {
    /// Greeting.
    pub message: &'static str,
    /// An id echoed from the path.
    pub id: u64,
}

/// Number of filler routes registered on both routers (realistic table size).
pub const FILLER_ROUTES: usize = 50;

/// The Chyabrung app.
pub fn chyabrung_app() -> chyabrung::App {
    use chyabrung::prelude::*;
    App::bare().routes(|route| {
        route.get("/", || async { "Hello, World!" });
        route.get("/json", || async { Json(Message { message: "Hello, World!", id: 0 }) });
        route.get("/users/{id}", |Path(id): Path<u64>| async move { Json(Message { message: "user", id }) });
        for i in 0..FILLER_ROUTES {
            route.get(&format!("/filler/{i}/items/{{id}}"), || async { "filler" });
        }
    })
}

/// The Axum app.
pub fn axum_app() -> axum::Router {
    use axum::extract::Path;
    use axum::routing::get;
    use axum::Json;
    let mut r = axum::Router::new()
        .route("/", get(|| async { "Hello, World!" }))
        .route("/json", get(|| async { Json(Message { message: "Hello, World!", id: 0 }) }))
        .route("/users/{id}", get(|Path(id): Path<u64>| async move { Json(Message { message: "user", id }) }));
    for i in 0..FILLER_ROUTES {
        r = r.route(&format!("/filler/{i}/items/{{id}}"), get(|| async { "filler" }));
    }
    r
}
