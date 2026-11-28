use crate::controllers::*;
use chyabrung::prelude::*;
use std::time::Duration;

pub fn routes(route: &mut Route) {
    route.prefix("/auth").middleware(rate_limit(20, Duration::from_secs(60))).group(|route| {
        route.post("/register", AuthController::register);
        route.post("/login", AuthController::login);
    });
    route.get("/me", AuthController::me);

    route.resource("/posts", PostController);

    route.get("/stats", StatsController::index);
    route.post("/upload", UploadController::store);
    route.get("/events", RealtimeController::events);
}
