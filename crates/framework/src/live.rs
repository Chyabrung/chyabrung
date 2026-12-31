//! Live updates: tell every open browser that something changed. For pages
//! whose buttons call Rust functions, see [`macro@crate::live`].
//!
//! ```html
//! <!-- views/orders/index.chy.rs -->
//! <ul id="orders" data-live="/live/orders">
//!     {% for order in orders %}<li>{{ order.title }}</li>{% endfor %}
//! </ul>
//! ```
//!
//! ```
//! # use chyabrung::prelude::*;
//! fn routes(route: &mut Route) {
//!     route.get("/live/orders", || async { live::listen("orders") });
//!     route.post("/orders", store);
//! }
//!
//! async fn store() -> Redirect {
//!     // ... save the order, then:
//!     live::refresh("orders");
//!     Redirect::to("/orders")
//! }
//! ```
//!
//! Browsers fetch their own page again and update only that element, so each
//! visitor sees what they are allowed to see.
//!
//! With several servers, or a separate queue worker, set `LIVE_CONNECTION` in
//! `.env` to `redis` or `pgsql`. The same calls then reach the visitors of
//! every server. Without it, they reach the visitors of the server they run on.

#[doc(hidden)]
pub use chyabrung_core::live::{
    Arg, Args, FromCallArg, FromRequestArg, IntoOutcome, IntoView, Live, LivePage, Outcome, Sealer,
};

use chyabrung_core::live;
use chyabrung_core::sse::Sse;
use chyabrung_core::{Result, View};

fn connect() {
    #[cfg(any(feature = "postgres", feature = "redis"))]
    chyabrung_db::live::connect();
    #[cfg(not(any(feature = "postgres", feature = "redis")))]
    {
        static WARN: std::sync::Once = std::sync::Once::new();
        WARN.call_once(|| {
            if chyabrung_core::config::env_value("LIVE_CONNECTION").is_some() {
                tracing::error!("live updates reach only this server: LIVE_CONNECTION needs `chy add redis` or `chy add postgres`");
            }
        });
    }
}

/// The stream for `data-live`: what is sent to `name` from now on.
pub fn listen(name: &str) -> Sse {
    connect();
    live::listen(name)
}

/// Gives `()` each time something is sent to `name`, from now on. For your
/// own streams, such as GraphQL subscriptions.
pub fn changes(name: &str) -> crate::futures_util::stream::BoxStream<'static, ()> {
    connect();
    live::changes(name)
}

/// Everybody listening to `name` fetches the element again from their page.
pub fn refresh(name: &str) {
    connect();
    live::refresh(name);
}

/// Add the HTML of `view` to the end of the element. Everybody gets the same HTML.
pub fn append(name: &str, view: View) -> Result<()> {
    connect();
    live::append(name, view)
}

/// Add the HTML of `view` to the start of the element. Everybody gets the same HTML.
pub fn prepend(name: &str, view: View) -> Result<()> {
    connect();
    live::prepend(name, view)
}

/// Show the HTML of `view` as the content of the element. Everybody gets the same HTML.
pub fn replace(name: &str, view: View) -> Result<()> {
    connect();
    live::replace(name, view)
}

/// Show a short message to everybody listening to `name`.
pub fn toast(name: &str, message: &str) {
    connect();
    live::toast(name, message);
}
