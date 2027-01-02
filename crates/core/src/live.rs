//! Live updates: tell every open browser that something changed. For pages
//! whose buttons call Rust functions, see [`LivePage`].
//!
//! ```html
//! <!-- views/orders/index.chy.rs -->
//! <ul id="orders" data-live="/live/orders">
//!     {% for order in orders %}<li>{{ order.title }}</li>{% endfor %}
//! </ul>
//! ```
//!
//! ```
//! # use chyabrung_core::prelude::*;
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

pub(crate) mod page;

pub use page::*;

use crate::error::Result;
use crate::sse::{Event, Sse};
use crate::view::View;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, RwLock};
use std::time::Duration;
use tokio::sync::broadcast::{self, error::RecvError};

type Channels = HashMap<String, broadcast::Sender<Event>>;

fn channels() -> MutexGuard<'static, Channels> {
    static CHANNELS: OnceLock<Mutex<Channels>> = OnceLock::new();
    CHANNELS.get_or_init(Mutex::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// Each tenant has channels of its own.
fn subscribe(name: &str) -> broadcast::Receiver<Event> {
    let name = crate::tenant::key(name);
    let mut channels = channels();
    channels.retain(|_, tx| tx.receiver_count() > 0);
    channels.entry(name).or_insert_with(|| broadcast::channel(64).0).subscribe()
}

/// Gives `()` each time something is sent to `name`, from now on. For your
/// own streams, such as GraphQL subscriptions.
pub fn changes(name: &str) -> futures_util::stream::BoxStream<'static, ()> {
    Box::pin(futures_util::stream::unfold(subscribe(name), |mut rx| async move {
        match rx.recv().await {
            Ok(_) | Err(RecvError::Lagged(_)) => Some(((), rx)),
            Err(RecvError::Closed) => None,
        }
    }))
}

/// The stream for `data-live`: what is sent to `name` from now on.
pub fn listen(name: &str) -> Sse {
    let rx = subscribe(name);
    let events = futures_util::stream::unfold(rx, |mut rx| async move {
        match rx.recv().await {
            Ok(event) => Some((event, rx)),
            // This visitor missed some: show the page as it is now.
            Err(RecvError::Lagged(_)) => Some((refresh_event(), rx)),
            Err(RecvError::Closed) => None,
        }
    });
    // The first comment opens the connection at once.
    let hello = futures_util::stream::iter([Event::default().comment("connected")]);
    Sse::plain(futures_util::StreamExt::chain(hello, events)).keep_alive(Duration::from_secs(20))
}

fn refresh_event() -> Event {
    Event::default().event("refresh").data("1")
}

fn send(name: &str, event: Event) {
    let name = &crate::tenant::key(name);
    let relay = relay().read().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some(relay) = relay {
        relay(name, event.as_str());
    }
    deliver(name, event);
}

fn deliver(name: &str, event: Event) {
    if let Some(tx) = channels().get(name) {
        let _ = tx.send(event);
    }
}

type Relay = Arc<dyn Fn(&str, &str) + Send + Sync>;

fn relay() -> &'static RwLock<Option<Relay>> {
    static RELAY: RwLock<Option<Relay>> = RwLock::new(None);
    &RELAY
}

/// Pass every event on to the other servers with `f(name, event)`.
#[doc(hidden)]
pub fn set_relay(f: impl Fn(&str, &str) + Send + Sync + 'static) {
    *relay().write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(f));
}

/// Show the visitors of this server an event from another one.
#[doc(hidden)]
pub fn receive(name: &str, event: String) {
    deliver(name, Event::from_wire(event));
}

/// Events may have been missed: everybody fetches their page again.
#[doc(hidden)]
pub fn refresh_all() {
    for tx in channels().values() {
        let _ = tx.send(refresh_event());
    }
}

/// Everybody listening to `name` fetches the element again from their page.
pub fn refresh(name: &str) {
    send(name, refresh_event());
}

/// Add the HTML of `view` to the end of the element. Everybody gets the same HTML.
pub fn append(name: &str, view: View) -> Result<()> {
    send(name, Event::default().event("append").data(view.render()?));
    Ok(())
}

/// Add the HTML of `view` to the start of the element. Everybody gets the same HTML.
pub fn prepend(name: &str, view: View) -> Result<()> {
    send(name, Event::default().event("prepend").data(view.render()?));
    Ok(())
}

/// Show the HTML of `view` as the content of the element. Everybody gets the same HTML.
pub fn replace(name: &str, view: View) -> Result<()> {
    send(name, Event::default().data(view.render()?));
    Ok(())
}

/// Show a short message to everybody listening to `name`.
pub fn toast(name: &str, message: &str) {
    send(name, Event::default().event("toast").data(message));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::response::IntoResponse;
    use http_body_util::BodyExt;

    async fn next(body: &mut crate::Body) -> String {
        String::from_utf8(body.frame().await.unwrap().unwrap().into_data().unwrap().to_vec()).unwrap()
    }

    #[tokio::test]
    async fn reaches_those_who_listen() {
        refresh("live-test");
        let mut a = listen("live-test").into_response().into_body();
        let mut b = listen("live-test").into_response().into_body();
        let mut other = listen("live-other").into_response().into_body();
        for body in [&mut a, &mut b, &mut other] {
            assert_eq!(next(body).await, ": connected\n\n");
        }
        refresh("live-test");
        toast("live-test", "Hi\nyou");
        toast("live-other", "Else");
        for body in [&mut a, &mut b] {
            assert_eq!(next(body).await, "event: refresh\ndata: 1\n\n");
            assert_eq!(next(body).await, "event: toast\ndata: Hi\ndata: you\n\n");
        }
        assert_eq!(next(&mut other).await, "event: toast\ndata: Else\n\n");
    }
}
