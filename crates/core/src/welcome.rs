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

const DOCS: &str = "https://github.com/Chyabrung/chyabrung/blob/main/docs";

/// A handler that renders the Chyabrung welcome page.
///
/// It shows the app name (`app.name` in `chyabrung.toml`), the framework
/// version and environment, links to the guides and the next commands to run.
/// Replace the `/` route with your own handler when you are ready.
pub async fn welcome() -> Html<String> {
    let cfg = Config::load().unwrap_or_default();
    let name: String = cfg.get_or("app.name", "Your app".to_string());
    Html(render(&name, &config::environment().to_string()))
}

fn render(app: &str, env: &str) -> String {
    let app = escape(app);
    let env = escape(env);
    let version = env!("CARGO_PKG_VERSION");
    let card = |href: &str, title: &str, text: &str| {
        format!(
            r#"<a class="card" href="{DOCS}/{href}" target="_blank" rel="noopener"><h3>{title}<span aria-hidden="true">→</span></h3><p>{text}</p></a>"#
        )
    };
    let cards = [
        card("getting-started.md", "Getting started", "Build and deploy your first app, step by step."),
        card("routing.md", "Routing", "Routes, parameters, groups, named routes and responses."),
        card("database.md", "Database", "Query builder, models, relationships and migrations."),
        card("auth.md", "Authentication", "Sessions, JWT, guards, roles, CSRF and OAuth."),
        card("frontend.md", "Frontend", "Server-rendered pages, islands and server functions."),
        card("cli.md", "The chy CLI", "Generators, migrations, builds and one-command deploys."),
    ]
    .concat();

    format!(
        r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{app} · Chyabrung</title>
<style>
  :root {{
    --bg: #f7f5f2; --panel: #ffffff; --text: #1d1b19; --muted: #6b655e; --line: #e7e2db;
    --accent: #c8102e; --accent-2: #003893; --code: #f1ede7;
    color-scheme: light dark;
  }}
  @media (prefers-color-scheme: dark) {{
    :root {{
      --bg: #12110f; --panel: #1b1a17; --text: #f2efea; --muted: #a39d94; --line: #2c2a26;
      --accent: #ff5468; --accent-2: #7aa2ff; --code: #24221e;
    }}
  }}
  * {{ box-sizing: border-box; }}
  body {{
    margin: 0; min-height: 100vh; background: var(--bg); color: var(--text);
    font: 16px/1.6 ui-sans-serif, system-ui, -apple-system, "Segoe UI", Roboto, sans-serif;
    display: flex; align-items: center; justify-content: center; padding: 48px 20px;
  }}
  main {{ width: 100%; max-width: 960px; }}
  header {{ display: flex; align-items: center; gap: 18px; margin-bottom: 40px; }}
  header svg {{ width: 64px; height: 64px; flex: none; }}
  h1 {{ font-size: 2rem; line-height: 1.2; margin: 0; letter-spacing: -0.02em; }}
  .meta {{ color: var(--muted); margin: 4px 0 0; font-size: .95rem; }}
  .status {{ display: inline-flex; align-items: center; gap: 8px; }}
  .dot {{ width: 8px; height: 8px; border-radius: 50%; background: #1f9d55; box-shadow: 0 0 0 4px rgba(31,157,85,.15); }}
  .pill {{ border: 1px solid var(--line); border-radius: 999px; padding: 1px 10px; font-size: .85rem; }}
  h2 {{ font-size: .8rem; text-transform: uppercase; letter-spacing: .08em; color: var(--muted); margin: 0 0 14px; }}
  .grid {{ display: grid; grid-template-columns: repeat(auto-fit, minmax(min(260px, 100%), 1fr)); gap: 14px; margin-bottom: 40px; }}
  .card {{
    display: block; background: var(--panel); border: 1px solid var(--line); border-radius: 14px;
    padding: 18px 20px; color: inherit; text-decoration: none; transition: border-color .15s, transform .15s;
  }}
  .card:hover, .card:focus-visible {{ border-color: var(--accent); transform: translateY(-2px); outline: none; }}
  .card h3 {{ margin: 0 0 4px; font-size: 1.02rem; display: flex; justify-content: space-between; }}
  .card h3 span {{ color: var(--accent); }}
  .card p {{ margin: 0; color: var(--muted); font-size: .92rem; }}
  .steps {{ background: var(--panel); border: 1px solid var(--line); border-radius: 14px; padding: 6px 20px; margin-bottom: 32px; }}
  .step {{ display: grid; grid-template-columns: 280px 1fr; gap: 16px; padding: 14px 0; border-bottom: 1px solid var(--line); align-items: center; }}
  .step:last-child {{ border-bottom: 0; }}
  code {{ font: .88rem ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; background: var(--code); padding: 3px 8px; border-radius: 6px; }}
  .step span {{ color: var(--muted); font-size: .92rem; }}
  footer {{ color: var(--muted); font-size: .88rem; display: flex; justify-content: space-between; flex-wrap: wrap; gap: 8px; }}
  footer a {{ color: var(--accent-2); }}
  @media (max-width: 640px) {{ .step {{ grid-template-columns: 1fr; gap: 4px; }} h1 {{ font-size: 1.6rem; }} }}
</style>
</head>
<body>
<main>
  <header>
    <svg viewBox="0 0 64 64" role="img" aria-label="Chyabrung drum">
      <ellipse cx="32" cy="18" rx="24" ry="9" fill="var(--accent-2)"/>
      <path d="M8 18v26c0 5 10.7 9 24 9s24-4 24-9V18c0 5-10.7 9-24 9S8 23 8 18z" fill="var(--accent)"/>
      <path d="M12 26l10 22M22 27l10 22M32 27l10 22M42 27l10 20" stroke="#fff" stroke-opacity=".35" stroke-width="2"/>
      <ellipse cx="32" cy="18" rx="18" ry="5.5" fill="#fff" fill-opacity=".9"/>
    </svg>
    <div>
      <h1>{app} is running</h1>
      <p class="meta"><span class="status"><span class="dot"></span>Chyabrung v{version}</span> · <span class="pill">{env}</span></p>
    </div>
  </header>

  <h2>Learn</h2>
  <div class="grid">{cards}</div>

  <h2>Next steps</h2>
  <div class="steps">
    <div class="step"><code>src/lib.rs</code><span>Replace this page: change the <code>"/"</code> route to your own handler.</span></div>
    <div class="step"><code>chy make:controller PostController</code><span>Generate a controller with CRUD handlers.</span></div>
    <div class="step"><code>chy make:model Post -m</code><span>Create a model and its migration, then run <code>chy migrate</code>.</span></div>
    <div class="step"><code>chy add ui</code><span>Add server-rendered pages, islands and server functions.</span></div>
  </div>

  <footer>
    <span>Build with rhythm. 🥁</span>
    <span><a href="{DOCS}/README.md" target="_blank" rel="noopener">Documentation</a> · <a href="https://github.com/Chyabrung/chyabrung" target="_blank" rel="noopener">GitHub</a> · <a href="https://docs.rs/chyabrung" target="_blank" rel="noopener">API reference</a></span>
  </footer>
</main>
</body>
</html>
"##
    )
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
