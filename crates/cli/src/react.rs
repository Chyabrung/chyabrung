//! React components in `views/react/`: `chy add react`, `chy make:react` and
//! building them to `dist/react/` with esbuild from the app's `node_modules`.

use crate::util::{ok, which, write_new, CliResult};
use chyabrung_core::react::{ENDINGS, OUT_DIR};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

const FOLDER: &str = "views/react";
const BUILD: &str = include_str!("../assets/react/build.mjs");
const COUNTER: &str = include_str!("../assets/react/Counter.jsx");
const WELCOME: &str = include_str!("../assets/react/Welcome.jsx");
const WELCOME_VIEW: &str = include_str!("../assets/react/welcome.chy.rs");
const WEB: &str = "src/routes/web.rs";

/// Whether the app has a React component.
pub fn used() -> bool {
    fn any(dir: &Path) -> bool {
        let entries = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path());
        entries.into_iter().any(|p| if p.is_dir() { any(&p) } else { p.extension().is_some_and(|e| ENDINGS.iter().any(|end| e == *end)) })
    }
    any(Path::new(FOLDER))
}

fn needs_node() -> CliResult {
    if which("node") && which("npm") {
        return Ok(());
    }
    Err("React components need Node.js: install it from https://nodejs.org".into())
}

fn npm(args: &[&str]) -> CliResult {
    crate::util::run(Command::new(if cfg!(windows) { "npm.cmd" } else { "npm" }).args(args).args(["--no-fund", "--no-audit"]))
}

/// Build the components. Does nothing when there are none.
pub fn build(release: bool) -> CliResult {
    if !used() {
        return Ok(());
    }
    if !which("node") {
        return needs_node();
    }
    if !["esbuild", "react", "react-dom"].iter().all(|p| Path::new("node_modules").join(p).is_dir()) {
        let listed = std::fs::read_to_string("package.json").is_ok_and(|p| p.contains("\"react\"") && p.contains("\"esbuild\""));
        let command = if listed { "npm install" } else { "chy add react" };
        return Err(format!("the React components in {FOLDER}/ need packages that are not installed: run `{command}`"));
    }
    let mut node = Command::new("node")
        .args(["--input-type=module", "-", if release { "release" } else { "dev" }, OUT_DIR])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to run node: {e}"))?;
    if let Some(mut stdin) = node.stdin.take() {
        stdin.write_all(BUILD.as_bytes()).map_err(|e| format!("failed to run node: {e}"))?;
    }
    let done = node.wait_with_output().map_err(|e| e.to_string())?;
    if !done.status.success() {
        return Err("a React component has errors (see above)".into());
    }
    if !done.stdout.is_empty() {
        ok(OUT_DIR);
    }
    Ok(())
}

/// `chy add react`
pub fn add(app: &Path) -> CliResult {
    needs_node()?;
    // npm would look for one in the folders above.
    if !app.join("package.json").exists() {
        write_new(&app.join("package.json"), "{\n  \"private\": true\n}\n")?;
    }
    npm(&["install", "react", "react-dom"])?;
    npm(&["install", "--save-dev", "esbuild"])?;
    let ignored = crate::util::read_or_empty(&app.join(".gitignore"))?;
    if let Some(ignored) = with_node_modules(&ignored) {
        std::fs::write(app.join(".gitignore"), ignored).map_err(|e| format!("cannot write .gitignore: {e}"))?;
    }
    if used() {
        println!("  next: `chy make:react Chart` creates a component");
        return Ok(());
    }
    if welcome(app)? {
        println!("  next: run `chy dev`. The first page is now views/react/Welcome.jsx");
        return Ok(());
    }
    write_new(&app.join(FOLDER).join("Counter.jsx"), COUNTER)?;
    println!("  next: write {{{{ react(\"Counter\", start=5) }}}} in a view and run `chy dev`");
    Ok(())
}

/// The welcome page of a new app, made with React. `false` when the app has a
/// first page of its own.
fn welcome(app: &Path) -> CliResult<bool> {
    let routes = std::fs::read_to_string(app.join(WEB)).unwrap_or_default();
    let view = app.join("views/welcome.chy.rs");
    let (Some(routes), false) = (with_welcome(&routes), view.exists()) else { return Ok(false) };
    let folder = app.join(FOLDER);
    write_new(&folder.join("Welcome.jsx"), WELCOME)?;
    for (name, text) in welcome_parts().ok_or("the welcome page has changed")? {
        write_new(&folder.join("welcome").join(name), &text)?;
    }
    write_new(&view, WELCOME_VIEW)?;
    std::fs::write(app.join(WEB), routes).map_err(|e| format!("cannot write {WEB}: {e}"))?;
    ok(&format!("updated {WEB}"));
    Ok(true)
}

/// The routes of a new app, with the first page made with React.
fn with_welcome(routes: &str) -> Option<String> {
    let routes = routes.replace("\r\n", "\n");
    let handler = "async fn home() -> View {
    let env = chyabrung::config::environment().to_string();
    view(\"welcome\", data! { app: env!(\"CARGO_PKG_NAME\"), version: chyabrung::VERSION, env })
}
";
    let old = "    route.get(\"/\", welcome).name(\"home\");\n";
    let end = routes.find(old).and_then(|at| Some(at + routes[at..].find("\n}\n")? + 3))?;
    let changed = format!("{}\n{handler}{}", &routes[..end], &routes[end..]);
    Some(changed.replacen(old, "    route.get(\"/\", home).name(\"home\");\n", 1))
}

/// The styles, the drawing and the script of the welcome page, as files that
/// a component can import.
fn welcome_parts() -> Option<[(&'static str, String); 2]> {
    let page = chyabrung_core::welcome::PAGE.replace("\r\n", "\n");
    let between = |from: &str, to: &str| {
        let at = page.find(from)? + from.len();
        Some(page[at..at + page[at..].find(to)?].trim_matches('\n').to_string())
    };
    let css = between("/* welcome */\n", "</style>")?;
    let css: String = css.lines().map(|l| format!("{}\n", l.strip_prefix("  ").unwrap_or(l))).collect();
    let drawing = format!("<svg{}</svg>", between("<button class=\"drum\" type=\"button\" aria-label=\"Play the drum\">\n    <svg", "</svg>")?);
    let scene = between("id=\"scene\">", "</script>")?;
    let script = between("// drum\n", "// end")?;
    let js = format!("export const drawing = `{drawing}`;\n\nexport const scene = `\n{scene}\n`;\n\nexport {script}\n");
    Some([("welcome.css", css), ("drum.js", js)])
}

fn with_node_modules(ignored: &str) -> Option<String> {
    if ignored.lines().any(|l| l.trim().trim_matches('/') == "node_modules") {
        return None;
    }
    let end = if ignored.is_empty() || ignored.ends_with('\n') { "" } else { "\n" };
    Some(format!("{ignored}{end}/node_modules\n"))
}

fn component(name: &str) -> String {
    format!("export default function {name}() {{\n  return <div>{name}</div>;\n}}\n")
}

/// `Chart` for `Chart.jsx`.
fn without_ending(name: &str) -> &str {
    ENDINGS.iter().find_map(|end| name.strip_suffix(end)?.strip_suffix('.')).unwrap_or(name)
}

/// `chy make:react Chart`, or `charts/Sales` in a folder.
pub fn make(name: &str) -> CliResult {
    let name = without_ending(name).replace(['\\', '.'], "/");
    let mut parts: Vec<String> = name.split('/').map(str::to_owned).collect();
    let last = crate::util::pascal(&parts.pop().unwrap_or_default());
    let valid = |p: &str| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if !last.starts_with(|c: char| c.is_ascii_alphabetic()) || !parts.iter().all(|p| valid(p)) {
        return Err("give the component a name, e.g. `chy make:react Chart`".into());
    }
    crate::util::package_name()?;
    parts.push(last.clone());
    let path = parts.join("/");
    if Path::new(FOLDER).join(format!("{path}.tsx")).exists() {
        return Err(format!("{FOLDER}/{path}.tsx already exists; nothing was created"));
    }
    write_new(&Path::new(FOLDER).join(format!("{path}.jsx")), &component(&last))?;
    if !Path::new("node_modules/react").is_dir() {
        println!("  React is not installed yet: run `chy add react`");
    }
    println!("  next: write {{{{ react(\"{path}\") }}}} in a view");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_node_modules_once() {
        assert_eq!(with_node_modules("/target").as_deref(), Some("/target\n/node_modules\n"));
        assert_eq!(with_node_modules("").as_deref(), Some("/node_modules\n"));
        assert!(with_node_modules("/target\nnode_modules/\n").is_none());
    }

    #[test]
    fn the_welcome_page_of_a_new_app() {
        let web = with_welcome(include_str!("../starter/src/routes/web.rs")).unwrap();
        assert!(web.contains("route.get(\"/\", home).name(\"home\");\n}\n\nasync fn home() -> View {"), "{web}");
        assert!(with_welcome(&web).is_none());
        let [(_, css), (_, js)] = welcome_parts().unwrap();
        assert!(css.starts_with(".welcome {") && !css.contains("body"), "{css}");
        assert!(css.lines().all(|l| !l.ends_with('{') || l.contains(".welcome") || l.contains('@')), "{css}");
        assert!(js.contains("export function startDrum(") && js.matches('`').count() == 4, "{js}");
    }

    #[test]
    fn makes_a_component() {
        assert_eq!(["Chart.jsx", "charts/Sales.tsx", "charts.Sales", "jsx"].map(without_ending), ["Chart", "charts/Sales", "charts.Sales", "jsx"]);
        assert_eq!(component("Chart"), "export default function Chart() {\n  return <div>Chart</div>;\n}\n");
    }
}
