//! A fullstack todo app.
//!
//! - Pages live in `app/` (file-based routing, rendered on the server).
//! - Interactive components are islands (`src/components.rs`), hydrated in
//!   the browser when the wasm bundle is built with `chy build`.
//! - Islands call server functions (`src/api.rs`) that use the database.

pub mod api;
pub mod components;

/// A todo item — shared by server and browser code.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Todo {
    pub id: i64,
    pub title: String,
    pub done: bool,
}

#[cfg(not(target_arch = "wasm32"))]
mod server;
#[cfg(not(target_arch = "wasm32"))]
pub use server::{app, migrator, static_paths};

/// Browser entry point: hydrate the islands on the page.
#[cfg(all(feature = "hydrate", target_arch = "wasm32"))]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn hydrate() {
    chyabrung::ui::hydrate_islands();
}
