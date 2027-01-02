//! Rust in the browser, for `<script lang="rust">` in Chyabrung views:
//!
//! ```html
//! <button id="plus">+</button> <span id="count">0</span>
//!
//! <script lang="rust">
//!     let mut count = 0;
//!     find("#plus").on_click(move || {
//!         count += 1;
//!         find("#count").set_text(count);
//!     });
//! </script>
//! ```
//!
//! `chy dev` and `chy build` compile these scripts. A script can use
//! everything in [`prelude`], `.await` and `?`.

#![warn(missing_docs)]
#![forbid(unsafe_code)]

mod duration;
mod element;
mod http;
mod scope;
mod state;

pub use duration::DurationExt;
pub use element::{create, find, find_all, Element, Event};
pub use http::{delete, get, patch, post, put, Error, Result};
pub use state::{state, State};

use scope::Scope;
use std::fmt::Display;
use std::future::Future;
use std::time::Duration;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};

/// What every script can use without importing it.
pub mod prelude {
    pub use crate::{
        after, create, delete, every, find, find_all, get, go, log, patch, post, put, refresh, sleep, spawn, state, toast, DurationExt, Element, Error,
        Event, Result, State,
    };
    pub use serde::{Deserialize, Serialize};
    pub use serde_json::{json, Value};
}

fn window() -> web_sys::Window {
    web_sys::window().expect("scripts run in a browser window")
}

/// Write to the browser's console.
pub fn log(message: impl Display) {
    web_sys::console::log_1(&message.to_string().into());
}

pub(crate) fn warn(message: &str) {
    web_sys::console::error_1(&message.into());
}

/// What a [`spawn`]ed task can end with: nothing, or a `Result`.
pub trait Outcome {
    /// Report an error to the console.
    #[doc(hidden)]
    fn report(self);
}
impl Outcome for () {
    fn report(self) {}
}
impl Outcome for Result<()> {
    fn report(self) {
        if let Err(e) = self {
            warn(&e.to_string());
        }
    }
}

/// Run async code from an event handler:
///
/// ```ignore
/// find("#save").on_click(|| spawn(async {
///     post::<Todo>("/api/todos", &json!({ "title": "Milk" })).await?;
///     refresh();
///     Ok(())
/// }));
/// ```
pub fn spawn<T: Outcome>(task: impl Future<Output = T> + 'static) {
    wasm_bindgen_futures::spawn_local(Scope::current().hold(async move { task.await.report() }));
}

/// Call a function of `browser.js`.
fn call(name: &str, args: &[JsValue]) -> bool {
    let run = || {
        let chy = js_sys::Reflect::get(&window(), &"chy".into()).ok()?;
        let f: js_sys::Function = js_sys::Reflect::get(&chy, &name.into()).ok()?.dyn_into().ok()?;
        f.apply(&chy, &args.iter().collect()).ok()
    };
    run().is_some()
}

/// Go to another page, without a full page load.
pub fn go(url: &str) {
    if !call("go", &[url.into()]) {
        let _ = window().location().set_href(url);
    }
}

/// Show the current page again with fresh data from the server, without a
/// full page load. The scroll position stays.
pub fn refresh() {
    if !call("refresh", &[]) {
        let _ = window().location().reload();
    }
}

/// Show a short message in the corner of the page: `toast("Saved!")`.
pub fn toast(message: impl Display) {
    let message = message.to_string();
    if !call("toast", &[message.as_str().into(), "success".into()]) {
        log(message);
    }
}

fn millis(time: Duration) -> i32 {
    i32::try_from(time.as_millis()).unwrap_or(i32::MAX)
}

/// Run `f` again and again, until the user leaves the page:
/// `every(5.seconds(), refresh)`. In a script of the layout it goes on, as
/// long as the pages have that layout.
pub fn every(time: Duration, mut f: impl FnMut() + 'static) {
    let scope = Scope::current();
    let id = std::rc::Rc::new(std::cell::Cell::new(0));
    let timer = id.clone();
    let tick = Closure::<dyn FnMut()>::new(move || {
        if scope.is_shown() {
            scope.enter(&mut f);
        } else {
            window().clear_interval_with_handle(timer.get());
        }
    });
    if let Ok(handle) = window().set_interval_with_callback_and_timeout_and_arguments_0(tick.as_ref().unchecked_ref(), millis(time)) {
        id.set(handle);
    }
    tick.forget();
}

/// Run `f` once after `time`, unless the user has left the page.
pub fn after(time: Duration, f: impl FnOnce() + 'static) {
    let scope = Scope::current();
    spawn(async move {
        sleep(time).await;
        if scope.is_shown() {
            f();
        }
    });
}

/// Wait: `sleep(300.milliseconds()).await`.
pub async fn sleep(time: Duration) {
    let promise = js_sys::Promise::new(&mut |resolve, _| {
        let _ = window().set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, millis(time));
    });
    let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
}

/// Start one script of a view (the code `chy` generates calls this).
#[doc(hidden)]
pub fn run(place: &'static str, script: impl Future<Output = Result<()>> + 'static) {
    static HOOK: std::sync::Once = std::sync::Once::new();
    HOOK.call_once(|| std::panic::set_hook(Box::new(|info| warn(&format!("Rust script: {info}")))));
    wasm_bindgen_futures::spawn_local(Scope::starting().hold(async move {
        if let Err(e) = script.await {
            warn(&format!("{place}: {e}"));
        }
    }));
}
