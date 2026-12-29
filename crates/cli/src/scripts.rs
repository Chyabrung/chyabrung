//! `<script lang="rust">` in views: collected into one small crate in
//! `target/`, compiled for the browser and written to `dist/rust/`.

use crate::util::{ok, step, CliResult};
use chyabrung_core::rust_script::{find, Script, OUT_DIR};
use std::path::{Path, PathBuf};
use std::process::Command;

const TARGET: &str = "wasm32-unknown-unknown";

struct View {
    /// `posts/index.chy.rs`, below `views/`.
    path: String,
    scripts: Vec<Script>,
}

fn collect(root: &Path, dir: &Path, out: &mut Vec<View>) -> std::io::Result<()> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)?.flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect(root, &path, out)?;
        } else if path.to_string_lossy().ends_with(".chy.rs") {
            let scripts = find(&std::fs::read_to_string(&path)?);
            if !scripts.is_empty() {
                let path = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().replace('\\', "/");
                out.push(View { path, scripts });
            }
        }
    }
    Ok(())
}

fn views() -> CliResult<Vec<View>> {
    let mut out = Vec::new();
    let root = Path::new("views");
    if root.is_dir() {
        collect(root, root, &mut out).map_err(|e| format!("cannot read views/: {e}"))?;
    }
    Ok(out)
}

/// Whether any view has a Rust script.
pub fn used() -> bool {
    views().is_ok_and(|v| !v.is_empty())
}

/// A module with the scripts of one view. Every line of code stays on the
/// line it has in the view, so compiler errors point to the right place.
fn module(view: &View) -> String {
    let mut out = String::new();
    let mut line = 1;
    for s in &view.scripts {
        while line < s.line {
            out.push('\n');
            line += 1;
        }
        out.push_str(&format!("#[allow(clippy::all)] pub async fn {}() -> chyabrung_browser::Result<()> {{ use chyabrung_browser::prelude::*; ", s.name));
        let code = s.code.replace("\r\n", "\n");
        out.push_str(&code);
        // A comment on the last line must not swallow the end.
        let last = code.rsplit('\n').next().unwrap_or("");
        line += code.matches('\n').count();
        if last.contains("//") {
            out.push('\n');
            line += 1;
        }
        out.push_str(" ;Ok(()) }");
    }
    out.push('\n');
    out
}

fn lib_source(views: &[View]) -> String {
    let mut out = String::from("#![allow(unused_imports, unused_mut, unreachable_code, redundant_semicolons, dead_code)]\nuse wasm_bindgen::prelude::*;\n\n");
    let mut done = std::collections::HashSet::new();
    for (i, v) in views.iter().enumerate() {
        out.push_str(&format!("#[path = \"../views/{}\"]\nmod view_{i};\n", v.path));
        for s in &v.scripts {
            if done.insert(&s.name) {
                out.push_str(&format!(
                    "#[wasm_bindgen]\npub fn {0}() {{\n    chyabrung_browser::run(\"views/{1}:{2}\", view_{i}::{0}());\n}}\n",
                    s.name, v.path, s.line
                ));
            }
        }
    }
    out
}

/// Where the `chyabrung-browser` crate comes from: next to the app's
/// `chyabrung` when that is a path, else crates.io.
fn browser_dependency(manifest: &str) -> CliResult<String> {
    let table: toml::Table = manifest.parse().map_err(|e| format!("Cargo.toml: {e}"))?;
    let dep = table.get("dependencies").and_then(|d| d.get("chyabrung"));
    let here = match dep.and_then(|d| d.get("path")).and_then(|p| p.as_str()) {
        Some(p) => Some(Path::new(p).join("../browser")),
        None if dep.and_then(|d| d.get("workspace")).is_some() => Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("../browser")),
        None => None,
    };
    Ok(match here {
        Some(path) => {
            let path = std::fs::canonicalize(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let path = path.to_string_lossy().replace('\\', "/");
            format!("{{ path = \"{}\" }}", path.strip_prefix("//?/").unwrap_or(&path))
        }
        None => format!("\"{}\"", env!("CARGO_PKG_VERSION")),
    })
}

fn manifest(browser: &str) -> String {
    // The version without the commit some builds append.
    let bindgen = wasm_bindgen_shared::version();
    let bindgen = bindgen.split_whitespace().next().unwrap_or_default();
    format!(
        r#"[package]
name = "chy-scripts"
version = "0.0.0"
edition = "2021"

[workspace]

[lib]
crate-type = ["cdylib"]

[dependencies]
chyabrung-browser = {browser}
wasm-bindgen = "={bindgen}"
serde = {{ version = "1", features = ["derive"] }}
serde_json = "1"

[profile.release]
opt-level = "s"
lto = true
codegen-units = 1
"#
    )
}

/// Whether this machine can compile for the browser.
pub fn has_target() -> bool {
    Command::new("rustc")
        .args(["--print", "target-libdir", "--target", TARGET])
        .output()
        .is_ok_and(|o| o.status.success() && Path::new(String::from_utf8_lossy(&o.stdout).trim()).is_dir())
}

/// Write a file only when it changes, so cargo rebuilds no more than needed.
fn write(path: &Path, content: &str) -> CliResult {
    if std::fs::read_to_string(path).is_ok_and(|old| old == content) {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(path, content).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

/// Compile the Rust scripts of all views. Does nothing when there are none,
/// or when they are the same as in the last build.
pub fn build(release: bool) -> CliResult {
    let views = views()?;
    if views.is_empty() {
        return Ok(());
    }
    let app = std::fs::read_to_string("Cargo.toml").map_err(|e| format!("Cargo.toml: {e}"))?;
    let manifest = manifest(&browser_dependency(&app)?);
    let lib = lib_source(&views);
    let modules: Vec<String> = views.iter().map(module).collect();
    let source = format!("{} {release}\n{manifest}{lib}{}", env!("CARGO_PKG_VERSION"), modules.concat());
    let target = PathBuf::from(crate::build::target_dir()).join("chy-scripts");
    let dir = target.join(crate::util::package_name()?);
    // What `dist/rust/` was built from, to skip needless builds.
    let stamp = dir.join("built-from");
    let built = Path::new(OUT_DIR).join("scripts_bg.wasm").is_file();
    if built && std::fs::read_to_string(&stamp).is_ok_and(|old| old == source) {
        return Ok(());
    }
    step("building the Rust scripts of the views");
    if !has_target() {
        return Err(format!("Rust scripts need the browser target, once: `rustup target add {TARGET}`"));
    }

    write(&dir.join("Cargo.toml"), &manifest)?;
    write(&dir.join("src/lib.rs"), &lib)?;
    for (view, code) in views.iter().zip(&modules) {
        write(&dir.join("views").join(&view.path), code)?;
    }
    let out = target.join("build");
    let mut cargo = Command::new("cargo");
    cargo.current_dir(&dir).args(["build", "--quiet", "--target", TARGET, "--target-dir"]).arg(&out);
    if release {
        cargo.arg("--release");
    }
    let status = cargo.status().map_err(|e| format!("failed to run cargo: {e}"))?;
    if !status.success() {
        return Err("a Rust script has errors (see above; the line numbers are those of the view)".into());
    }
    let wasm = out.join(TARGET).join(if release { "release" } else { "debug" }).join("chy_scripts.wasm");
    let mut bindgen = wasm_bindgen_cli_support::Bindgen::new();
    bindgen.input_path(&wasm).out_name("scripts").typescript(false);
    bindgen.web(true).and_then(|b| b.generate(OUT_DIR)).map_err(|e| format!("cannot prepare the scripts for the browser: {e:#}"))?;
    if release && crate::util::which("wasm-opt") {
        let file = format!("{OUT_DIR}/scripts_bg.wasm");
        let _ = crate::util::run(Command::new("wasm-opt").args(["-Oz", &file, "-o", &file]));
    }
    write(&stamp, &source)?;
    ok("dist/rust");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_stays_on_its_line() {
        let html = "<p>\n</p>\n<script lang=\"rust\">\n    let a = 1; // one\n    log(a);\n</script>\n<b></b>\n<script lang=\"rust\">log(2) // two</script>\n";
        let view = View { path: "x.chy.rs".into(), scripts: find(html) };
        let code = module(&view);
        assert!(code.lines().nth(3).unwrap().contains("let a = 1; // one"), "{code}");
        assert!(code.lines().nth(4).unwrap().contains("log(a);"), "{code}");
        assert!(code.lines().nth(7).unwrap().contains("log(2) // two"), "{code}");
        assert!(code.lines().nth(8).unwrap().contains("Ok(())"), "{code}");
        assert_eq!(lib_source(&[view]).matches("#[wasm_bindgen]").count(), 2);
    }

    #[test]
    fn finds_the_browser_crate() {
        assert_eq!(browser_dependency("[dependencies]\nchyabrung = \"0.2\"").unwrap(), format!("\"{}\"", env!("CARGO_PKG_VERSION")));
        assert!(browser_dependency("[dependencies]\nchyabrung = { workspace = true }").unwrap().ends_with("crates/browser\" }"));
        let m: toml::Table = manifest("\"1\"").parse().unwrap();
        assert!(m["dependencies"]["wasm-bindgen"].as_str().unwrap().starts_with("=0.2."));
    }
}
