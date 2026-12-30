//! The documentation website.
//!
//! ```sh
//! cargo run -p website                         # http://127.0.0.1:2008/docs, re-reads docs/*.md on every request
//! cargo run -p website -- --export dist/site    # static site (add --base /repo for GitHub Pages sub-paths)
//! ```

use chyabrung::prelude::*;
use std::path::PathBuf;
use std::sync::Arc;
use website::{export, Site, CSS, FAVICON, JS};

fn arg(name: &str) -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
}

fn asset(body: &'static str, content_type: &'static str) -> Response {
    (StatusCode::OK, [("content-type", content_type), ("cache-control", "public, max-age=300")], body).into_response()
}

#[tokio::main]
async fn main() {
    let dir = std::env::var("DOCS_DIR").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../docs")));
    let mut site = Site::new(dir.clone());
    if let Some(base) = arg("--base") {
        site.base = base.trim_end_matches('/').to_string();
    }

    if let Some(out) = arg("--export") {
        match export(&site, std::path::Path::new(&out)) {
            Ok(files) => println!("exported {} files to {out}", files.len()),
            Err(e) => {
                eprintln!("export failed: {e}");
                std::process::exit(1);
            }
        }
        return;
    }

    let site = Arc::new(site);
    let home = format!("/docs/{}", site.home());
    let (h1, h2) = (home.clone(), home);
    let addr = std::env::var("DOCS_ADDR").unwrap_or_else(|_| "127.0.0.1:2008".into());
    App::new()
        .state(site)
        .routes(|route| {
            route.get("/", move || {
                let to = h1.clone();
                async move { Redirect::temporary(to) }
            });
            route.get("/docs", move || {
                let to = h2.clone();
                async move { Redirect::temporary(to) }
            });
            route.get("/docs/{page}", |Path(page): Path<String>, State(site): State<Arc<Site>>| async move {
                match site.page(&page) {
                    Some(html) => Html(html).into_response(),
                    None => Error::not_found(format!("No documentation page `{page}`")).into_response(),
                }
            });
            route.get("/_docs/site.css", || async { asset(CSS, "text/css; charset=utf-8") });
            route.get("/_docs/site.js", || async { asset(JS, "text/javascript; charset=utf-8") });
            route.get("/_docs/favicon.svg", || async { asset(FAVICON, "image/svg+xml") });
        })
        .static_files("/docs/assets", dir.join("assets"))
        .listen(&addr)
        .await;
}
