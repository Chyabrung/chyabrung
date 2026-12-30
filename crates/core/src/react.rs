//! `{{ react("Chart", sales=sales) }}` in views: a place that a React component
//! from `views/react/` fills in the browser. `chy` builds the components to
//! `dist/react/`.

use crate::dev_page::escape;
use crate::{Error, Result};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, OnceLock};

/// Where `chy` puts the built components of an app.
pub const OUT_DIR: &str = "dist/react";
/// The list of what was built, in [`OUT_DIR`].
pub const MANIFEST: &str = "manifest.json";
/// The folder of the components, in `views/`.
pub const FOLDER: &str = "react";
/// The endings a component can have.
pub const ENDINGS: [&str; 2] = ["jsx", "tsx"];
/// Where they are served.
pub(crate) const URL: &str = "/_chy/react";

/// The files of one component. Their names change when their content does.
#[derive(Debug, Clone, Deserialize)]
struct Built {
    js: String,
    css: Option<String>,
}

type Manifest = HashMap<String, Built>;

fn read_manifest() -> Arc<Manifest> {
    let text = std::fs::read_to_string(Path::new(OUT_DIR).join(MANIFEST)).unwrap_or_default();
    Arc::new(serde_json::from_str(&text).unwrap_or_default())
}

/// In development it is read each time, since `chy dev` builds while the app runs.
fn manifest() -> Arc<Manifest> {
    static BUILT: OnceLock<Arc<Manifest>> = OnceLock::new();
    if cfg!(debug_assertions) {
        return read_manifest();
    }
    BUILT.get_or_init(read_manifest).clone()
}

/// Whether the component `name` has a file: `Chart`, or `charts/Sales` in a folder.
pub(crate) fn exists(views: &Path, name: &str) -> bool {
    let plain = |part: &str| !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    name.split('/').all(plain) && ENDINGS.iter().any(|end| views.join(FOLDER).join(format!("{name}.{end}")).is_file())
}

/// The names of all components, for "did you mean".
pub(crate) fn names(views: &Path) -> Vec<String> {
    fn collect(root: &Path, dir: &Path, out: &mut Vec<String>) {
        for path in std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()) {
            if path.is_dir() {
                collect(root, &path, out);
            } else if path.extension().is_some_and(|e| ENDINGS.iter().any(|end| e == *end)) {
                let name = path.strip_prefix(root).unwrap_or(&path).with_extension("");
                out.push(name.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let mut out = Vec::new();
    let root = views.join(FOLDER);
    collect(&root, &root, &mut out);
    out
}

pub(crate) fn missing(name: &str) -> String {
    format!("there is no React component `{name}`: it would be the file `views/{FOLDER}/{name}.jsx`")
}

/// The element for a component. `inside` shows until it has started.
pub(crate) fn tag(views: &Path, name: &str, props: &serde_json::Value, inside: &str) -> Result<String> {
    if !exists(views, name) {
        return Err(Error::internal(missing(name)));
    }
    let mut out = format!("<div data-react=\"{name}\" data-props=\"{}\"", escape(&props.to_string()));
    // Without a build the browser says what to do.
    if let Some(built) = manifest().get(name) {
        out.push_str(&format!(" data-src=\"{URL}/{}\"", escape(&built.js)));
        if let Some(css) = &built.css {
            out.push_str(&format!(" data-css=\"{URL}/{}\"", escape(css)));
        }
    }
    out.push_str(&format!(">{inside}</div>"));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_place_for_a_component() {
        let dir = std::env::temp_dir().join(format!("chy-react-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("react/charts")).unwrap();
        std::fs::write(dir.join("react/charts/Sales.tsx"), "").unwrap();
        std::fs::write(dir.join("react/helper.js"), "").unwrap();
        std::fs::write(dir.join("Secret.jsx"), "").unwrap();
        let html = tag(&dir, "charts/Sales", &json!({ "title": "\"><script>" }), "<p>Loading</p>").unwrap();
        assert_eq!(
            html,
            "<div data-react=\"charts/Sales\" data-props=\"{&quot;title&quot;:&quot;\\&quot;&gt;&lt;script&gt;&quot;}\"><p>Loading</p></div>"
        );
        assert_eq!(names(&dir), ["charts/Sales"]);
        for wrong in ["Sales", "helper", "../Secret", "", "charts/", "charts\\Sales"] {
            assert!(tag(&dir, wrong, &json!({}), "").is_err(), "{wrong}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
