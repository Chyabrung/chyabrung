//! # Web routes: pages people open in a browser
//!
//! Put HTML pages here: the home page, an about page, a dashboard. The
//! browser's WebSocket lives here too. JSON endpoints belong in `api.rs`.
//!
//! ```ignore
//! route.get("/about", PageController::about);
//! ```

use crate::controllers::*;
use chyabrung::prelude::*;

/// The browser routes.
pub fn routes(route: &mut Route) {
    route.get("/", welcome); // the welcome page: replace it with your own handler
    route.get("/ws", RealtimeController::socket);
}
