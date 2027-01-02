//! Plugins: parts of an app that others can use, in a crate of their own.
//!
//! ```
//! use chyabrung_core::prelude::*;
//!
//! pub struct Reports;
//!
//! impl Plugin for Reports {
//!     fn name(&self) -> &'static str {
//!         "reports"
//!     }
//!
//!     fn setup(self, app: App) -> App {
//!         app.routes(|route| {
//!             route.get("/reports", || async { "All reports" });
//!         })
//!     }
//! }
//!
//! let app = App::new().plugin(Reports);
//! ```

use crate::app::App;
use crate::error::{Error, Result};
use std::collections::HashMap;

/// The views of a plugin, as `(name, source)`. `chyabrung::plugin::views!()`
/// makes them from its folder `views/`.
pub type PluginViews = &'static [(&'static str, &'static str)];

/// A part of an app in a crate of its own. Add it with [`App::plugin`].
pub trait Plugin: Sized {
    /// Its name, such as `reports`: small letters, digits, `-` and `_`. Its
    /// views are called `reports::index`.
    fn name(&self) -> &'static str;

    /// Add what the plugin has to the app: state, middleware, routes and
    /// everything else an [`App`] can do.
    fn setup(self, app: App) -> App;

    /// Its views: `chyabrung::plugin::views!()`. An app changes one by making
    /// `views/plugins/<plugin>/<view>.chy.rs`.
    fn views(&self) -> PluginViews {
        &[]
    }
}

/// The plugins of an app.
#[derive(Default)]
pub(crate) struct Plugins {
    names: Vec<&'static str>,
    views: HashMap<String, &'static str>,
    problem: Option<Error>,
}

impl Plugins {
    /// Note a plugin. `false` when it can't be added; [`Plugins::finish`] says why.
    pub(crate) fn add(&mut self, plugin: &impl Plugin) -> bool {
        let name = plugin.name();
        match self.try_add(name, plugin.views()) {
            Ok(()) => true,
            Err(e) => {
                self.problem.get_or_insert(e);
                false
            }
        }
    }

    fn try_add(&mut self, name: &'static str, views: PluginViews) -> Result<()> {
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_') {
            return Err(Error::internal(format!("`{name}` is not a name for a plugin: use small letters, digits, - and _")));
        }
        if self.names.contains(&name) {
            return Err(Error::internal(format!("the plugin `{name}` is added twice: remove one of the `.plugin(...)` lines")));
        }
        for (view, source) in views {
            if !crate::rust_script::find(source).is_empty() {
                return Err(Error::internal(format!(
                    "the view `{name}::{view}` has a `<script lang=\"rust\">`, which does not work in plugins: use JavaScript there"
                )));
            }
            self.views.insert(format!("{name}::{view}"), source);
        }
        self.names.push(name);
        Ok(())
    }

    /// The views of all plugins, or what went wrong.
    pub(crate) fn finish(self) -> Result<HashMap<String, &'static str>> {
        match self.problem {
            Some(problem) => Err(problem),
            None => Ok(self.views),
        }
    }
}
