//! Static site generation: render pages to HTML files.
//!
//! ```ignore
//! let paths = ["/".to_string(), "/about".to_string()];
//! let svc = app().into_service()?;
//! chyabrung::ssg::export(&svc, &paths, "dist/site").await?;
//! ```
//!
//! `chy build --static` runs your app with `--export <dir>`; call
//! [`export_requested`] at startup to support it.

use crate::navigation::{BROWSER_JS, BROWSER_JS_PATH};
use crate::{AppService, Body, Error, Result};
use std::path::{Path, PathBuf};

/// A part of a path as the name of a file: servers look for `café`, not for
/// `caf%C3%A9`. One that would leave the folder stays as it is.
fn file_name(part: &str) -> String {
    let name = percent_encoding::percent_decode_str(part).decode_utf8_lossy().into_owned();
    if name.contains(['/', '\\', ':', '\0']) || name == ".." {
        part.to_string()
    } else {
        name
    }
}

/// Output file for a route path: `/` → `index.html`, `/about` → `about/index.html`.
pub fn output_path(out_dir: &Path, route: &str) -> PathBuf {
    let trimmed = route.trim_matches('/');
    if trimmed.is_empty() {
        out_dir.join("index.html")
    } else {
        let mut p = out_dir.to_path_buf();
        for seg in trimmed.split('/') {
            p.push(file_name(seg));
        }
        p.join("index.html")
    }
}

/// Render each path through the app and write it under `out_dir`. What is not
/// HTML keeps its name: `/robots.txt` → `robots.txt`.
/// Returns the written files. Fails on any non-2xx response.
pub async fn export(service: &AppService, paths: &[String], out_dir: impl AsRef<Path>) -> Result<Vec<PathBuf>> {
    let out_dir = out_dir.as_ref();
    let mut written = Vec::new();
    for path in paths {
        let req = http::Request::builder()
            .uri(path.as_str())
            .header("accept", "text/html")
            .body(Body::empty())
            .map_err(|e| Error::internal(format!("Invalid path `{path}`: {e}")))?;
        let res = service.call(req).await;
        let status = res.status();
        let kind = res.headers().get(http::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or_default();
        let file = if kind.starts_with("text/html") { output_path(out_dir, path) } else { path.trim_matches('/').split('/').fold(out_dir.to_path_buf(), |dir, part| dir.join(file_name(part))) };
        let body = res.into_body().to_bytes().await.map_err(|e| Error::internal(format!("Rendering {path} failed: {e}")))?;
        if !status.is_success() {
            return Err(Error::internal(format!("SSG: {path} returned {status}")));
        }
        if let Some(parent) = file.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        tokio::fs::write(&file, &body).await?;
        tracing::info!("exported {path} -> {}", file.display());
        written.push(file);
    }
    // The script the exported pages load.
    let script = out_dir.join(BROWSER_JS_PATH.trim_start_matches('/'));
    if let Some(parent) = script.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    tokio::fs::write(&script, BROWSER_JS).await?;
    copy_dir(Path::new(crate::rust_script::OUT_DIR), &out_dir.join(crate::rust_script::URL.trim_start_matches('/')))?;
    copy_dir(Path::new(crate::react::OUT_DIR), &out_dir.join(crate::react::URL.trim_start_matches('/')))?;
    Ok(written)
}

/// The directory passed as `--export <dir>` on the command line, if any.
pub fn export_requested() -> Option<PathBuf> {
    let args: Vec<String> = std::env::args().collect();
    args.iter().position(|a| a == "--export").map(|i| PathBuf::from(args.get(i + 1).cloned().unwrap_or_else(|| "dist/site".into())))
}

/// Copy a directory tree (e.g. `public/` into the export).
pub fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    if !from.is_dir() {
        return Ok(());
    }
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)?.flatten() {
        let p = e.path();
        let dest = to.join(e.file_name());
        if p.is_dir() {
            copy_dir(&p, &dest)?;
        } else {
            std::fs::copy(&p, &dest)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths() {
        let o = Path::new("out");
        assert_eq!(output_path(o, "/"), Path::new("out/index.html"));
        assert_eq!(output_path(o, "/blog/hello"), Path::new("out").join("blog").join("hello").join("index.html"));
        assert_eq!(output_path(o, "/caf%C3%A9"), Path::new("out").join("café").join("index.html"));
        assert_eq!(output_path(o, "/%2e%2e/a%2Fb"), Path::new("out").join("%2e%2e").join("a%2Fb").join("index.html"));
    }
}
