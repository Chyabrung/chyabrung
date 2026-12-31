use crate::controllers::{AuthController, TicketController};
use crate::middleware::verified;
use chyabrung::prelude::*;

pub fn routes(route: &mut Route) {
    route.middleware(require_login()).group(|route| {
        route.get("/tickets", TicketController::index);
        route.post("/tickets", TicketController::store).middleware(verified).middleware(Throttle::per_hour(30).bucket("tickets"));
        route.get("/tickets/{ticket}", TicketController::show);
        route.post("/tickets/{ticket}/comments", TicketController::comment).middleware(Throttle::per_minute(20).bucket("comments"));
        route.post("/tickets/{ticket}/assign", TicketController::assign);
        route.post("/tickets/{ticket}/close", TicketController::close);
    });
    route.get("/stats", TicketController::stats).middleware(require_role("agent"));

    route.prefix("/auth").group(|route| {
        route.post("/register", AuthController::register).middleware(Throttle::per_minute(10).bucket("register"));
        route.post("/login", AuthController::login).middleware(Throttle::per_minute(10).bucket("login"));
        route.post("/logout", AuthController::logout);
        route.post("/forgot-password", AuthController::forgot_password).middleware(Throttle::per_minute(5).bucket("forgot"));
        route.post("/reset-password", AuthController::reset_password).middleware(Throttle::per_minute(10).bucket("reset"));
        route.get("/verify-email/{id}/{token}", AuthController::verify_email);
        route.middleware(require_login()).group(|route| {
            route.get("/me", AuthController::me);
            route.post("/resend-verification", AuthController::resend_verification).middleware(Throttle::per_minute(2).bucket("verify"));
            route.post("/change-password", AuthController::change_password).middleware(Throttle::per_minute(10).bucket("password"));
            route.post("/logout-others", AuthController::logout_others).middleware(Throttle::per_minute(10).bucket("password"));
        });
    });
}
