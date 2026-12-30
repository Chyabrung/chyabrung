//! What a script belongs to: the page, or the layout around it, which stays
//! while the user moves between pages. Timers stop with it.

use std::cell::Cell;
use std::future::Future;

thread_local! {
    static CURRENT: Cell<Option<Scope>> = const { Cell::new(None) };
}

/// A counter of `browser.js`, and its value when the script started.
#[derive(Clone, Copy)]
pub(crate) struct Scope {
    in_layout: bool,
    count: Option<f64>,
}

fn read(name: &str) -> wasm_bindgen::JsValue {
    js_sys::Reflect::get(&crate::window(), &name.into()).unwrap_or_default()
}

fn count(in_layout: bool) -> Option<f64> {
    read(if in_layout { "__chyFrame" } else { "__chyPage" }).as_f64()
}

impl Scope {
    /// That of a script `browser.js` is starting.
    pub fn starting() -> Self {
        let in_layout = read("__chyScope").as_string().as_deref() == Some("__chyFrame");
        Self { in_layout, count: count(in_layout) }
    }

    /// That of the code running now.
    pub fn current() -> Self {
        CURRENT.get().unwrap_or_else(|| Self { in_layout: false, count: count(false) })
    }

    /// Whether the page or layout is still shown.
    pub fn is_shown(self) -> bool {
        self.count == count(self.in_layout)
    }

    /// Run `f` as a part of this scope.
    pub fn enter<T>(self, f: impl FnOnce() -> T) -> T {
        let before = CURRENT.replace(Some(self));
        let out = f();
        CURRENT.set(before);
        out
    }

    /// Run a task as a part of this scope.
    pub async fn hold<F: Future>(self, task: F) -> F::Output {
        let mut task = Box::pin(task);
        std::future::poll_fn(move |cx| self.enter(|| task.as_mut().poll(cx))).await
    }
}
