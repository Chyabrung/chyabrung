//! The welcome page new projects show at `/`.
//!
//! ```no_run
//! # use chyabrung_core::prelude::*;
//! App::new().routes(|route| {
//!     route.get("/", chyabrung_core::welcome);
//! });
//! ```

use crate::config::{self, Config};
use crate::dev_page::escape;
use crate::response::Html;

/// The page, with `{app}`, `{version}` and `{env}` in it. `chy add react` makes
/// the same page with React from it.
#[doc(hidden)]
pub const PAGE: &str = include_str!("welcome.html");

/// A handler that renders the Chyabrung welcome page.
///
/// It shows a 3D drum you can turn and play, the app name (`app.name` in
/// `chyabrung.toml`), the framework version and environment, and links to the
/// documentation.
/// Replace the `/` route with your own handler when you are ready.
pub async fn welcome() -> Html<String> {
    let cfg = Config::load().unwrap_or_default();
    let name: String = cfg.get_or("app.name", "Your app".to_string());
    Html(render(&name, &config::environment().to_string()))
}

fn render(app: &str, env: &str) -> String {
    PAGE.replace("{version}", crate::VERSION).replace("{env}", &escape(env)).replace("{app}", &escape(app))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_escaped_app_name() {
        let html = render("<shop>", "development");
        assert!(html.contains("&lt;shop&gt; is running"));
        assert!(!html.contains("<shop>"));
        assert!(html.contains(env!("CARGO_PKG_VERSION")));
    }
}
