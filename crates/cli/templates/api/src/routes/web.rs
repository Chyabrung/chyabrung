use crate::controllers::*;
use chyabrung::prelude::*;

pub fn routes(route: &mut Route) {
    route.get("/", welcome);
    route.get("/ws", RealtimeController::socket);
}
