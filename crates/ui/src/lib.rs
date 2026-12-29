//! # chyabrung-ui
//!
//! The Chyabrung frontend, built on [Leptos](https://leptos.dev):
//!
//! - **File-based routing** with `chyabrung::ui::file_routes!()`: `app/page.rs` → `/`,
//!   `app/users/[id]/page.rs` → `/users/{id}`, layouts, loading and error pages.
//! - **Server-side rendering** of every page, with **streaming** of
//!   `loading.rs` while async pages fetch data.
//! - **Navigation without page loads**: links and forms replace only the part
//!   of the page that changed.
//! - **Forms** with [`PageContext::form`]: CSRF token, messages and typed values.
//! - **Islands hydration**: mark interactive components `#[island]` and they
//!   hydrate in the browser with full signal reactivity.
//! - **Server functions** with `#[server]`: call backend code from components.
//! - **Static site generation** ([`ssg`]) and **Tailwind CSS** ([`tailwind`]).
//!
//! ```ignore
//! // src/main.rs
//! use chyabrung::prelude::*;
//! chyabrung::ui::file_routes!();
//!
//! #[tokio::main]
//! async fn main() {
//!     App::new().pages(pages()).static_files("/assets", "public").listen("0.0.0.0:2007").await;
//! }
//!
//! // app/page.rs
//! use chyabrung::ui::prelude::*;
//! pub fn page(cx: PageContext) -> impl IntoView {
//!     cx.title("Home");
//!     view! { <h1 class="text-3xl font-bold">"Hello from Chyabrung 🥁"</h1> }
//! }
//! ```

#![warn(missing_docs)]
#![forbid(unsafe_code)]

mod errors;
pub mod server_fn;

pub use errors::{PageError, ServerFnError};

#[cfg(not(target_arch = "wasm32"))]
mod document;
#[cfg(not(target_arch = "wasm32"))]
mod form;
#[cfg(not(target_arch = "wasm32"))]
mod pages;
#[cfg(not(target_arch = "wasm32"))]
pub mod ssg;
#[cfg(not(target_arch = "wasm32"))]
pub mod tailwind;

#[cfg(not(target_arch = "wasm32"))]
pub use document::{render_to_string, Document};
#[cfg(not(target_arch = "wasm32"))]
pub use form::PageForm;
#[cfg(not(target_arch = "wasm32"))]
pub use pages::{AppUiExt, ErrorFn, LayoutFn, LoadingFn, PageContext, PageDef, PageFn, Pages};

#[cfg(target_arch = "wasm32")]
mod client;
#[cfg(target_arch = "wasm32")]
pub use client::hydrate_islands;

/// Leptos itself, for anything not covered by the prelude.
pub use leptos;
pub use leptos::prelude::{AnyView, IntoAny, IntoView};

/// Commonly used UI items: Leptos components, views and signals plus the Chyabrung page types.
pub mod prelude {
    pub use leptos::prelude::{
        component, island, view, AnyView, Children, ChildrenFn, ClassAttribute, Effect, ElementChild, For,
        Get, GlobalAttributes, IntoAny, IntoView, Memo, OnAttribute, PropAttribute, ReadSignal, RwSignal, Set,
        Show, Signal, StyleAttribute, Update, With, WriteSignal, signal,
    };

    pub use crate::{PageError, ServerFnError};
    #[cfg(not(target_arch = "wasm32"))]
    pub use crate::{PageContext, Pages};
}

#[doc(hidden)]
pub mod __private {
    pub use leptos::prelude::IntoAny;
    pub use serde;
    #[cfg(not(target_arch = "wasm32"))]
    pub use bytes::Bytes;
    #[cfg(not(target_arch = "wasm32"))]
    pub use inventory;
}
