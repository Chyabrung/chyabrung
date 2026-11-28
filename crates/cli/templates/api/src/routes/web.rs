//! # Web routes: pages people open in a browser
//!
//! Put HTML pages here: the home page, an about page, a dashboard.
//! JSON endpoints belong in `api.rs`.
//!
//! ```ignore
//! app.get("/", home_controller::index)
//!     .get("/about", home_controller::about)
//! ```

use chyabrung::prelude::*;

/// Add the browser pages to the app.
pub fn register(app: App) -> App {
    app.get("/", welcome) // the welcome page: replace it with your own handler
}
