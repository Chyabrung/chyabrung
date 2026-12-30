//! `chy add ui`, `chy add pwa` and `chy add seo`: files for the frontend of an app.

use crate::util::{ok, CliResult};
use std::path::Path;

const KIT: &str = include_str!("../assets/ui.chy.rs");
const DARK: &str = include_str!("../assets/dark.css");
const ICON: &str = include_str!("../assets/pwa/icon.svg");
const OFFLINE: &str = include_str!("../assets/pwa/offline.chy.rs");
const SEO: &str = include_str!("../assets/seo.rs.txt");
const LAYOUT: &str = "views/layouts/app.chy.rs";

/// Write a file of the app, unless it is there: it may have been changed.
fn write(app: &Path, name: &str, text: &str) -> CliResult {
    let file = app.join(name);
    if file.exists() {
        println!("  kept {name}, which is already there");
        return Ok(());
    }
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(&file, text).map_err(|e| format!("cannot write {}: {e}", file.display()))?;
    ok(&format!("created {name}"));
    Ok(())
}

/// Make `dark:` follow the visitor's choice, and the system without one.
fn with_dark(css: &str) -> Option<String> {
    if css.contains("@custom-variant dark") {
        return None;
    }
    // `@import` has to come first in a stylesheet.
    let at = css.rfind("@import").or_else(|| css.rfind("@source")).map_or(0, |i| css[i..].find('\n').map_or(css.len(), |n| i + n + 1));
    let gap = if at == css.len() && !css.ends_with('\n') && at > 0 { "\n" } else { "" };
    Some(format!("{}{gap}\n{DARK}{}", &css[..at], &css[at..]))
}

/// The layout with the theme on `<html>`.
fn with_theme(layout: &str) -> Option<String> {
    let at = layout.find("<html")?;
    let end = at + layout[at..].find('>')?;
    (!layout.contains("data-theme=")).then(|| format!("{} data-theme=\"{{{{ theme }}}}\"{}", &layout[..end], &layout[end..]))
}

/// The layout with the links that make the app installable.
fn with_manifest(layout: &str) -> Option<String> {
    let at = layout.find("</head>")?;
    let links = "    <link rel=\"manifest\" href=\"/assets/manifest.webmanifest\">\n    <link rel=\"icon\" href=\"/assets/icon.svg\">\n    <meta name=\"theme-color\" content=\"#1c1917\">\n";
    (!layout.contains("rel=\"manifest\"")).then(|| format!("{}{links}{}", &layout[..at], &layout[at..]))
}

/// Change a file with `f`, which gives `None` when there is nothing to do.
fn change(app: &Path, name: &str, f: impl Fn(&str) -> Option<String>) -> CliResult {
    let file = app.join(name);
    let Ok(text) = std::fs::read_to_string(&file) else { return Ok(()) };
    if let Some(new) = f(&text) {
        std::fs::write(&file, new).map_err(|e| format!("cannot write {}: {e}", file.display()))?;
        ok(&format!("changed {name}"));
    }
    Ok(())
}

/// The components in `views/components/ui.chy.rs`, and dark mode.
pub fn add_ui(app: &Path) -> CliResult {
    write(app, "views/components/ui.chy.rs", KIT)?;
    if !app.join("style/app.css").exists() {
        write(app, "style/app.css", "@import \"tailwindcss\";\n@source \"../views\";\n")?;
    }
    change(app, "style/app.css", with_dark)?;
    change(app, LAYOUT, with_theme)
}

/// What a phone or computer needs to install the app.
pub fn add_pwa(app: &Path, name: &str) -> CliResult {
    let manifest = serde_json::json!({
        "name": name,
        "short_name": name,
        "id": "/",
        "start_url": "/",
        "display": "standalone",
        "background_color": "#1c1917",
        "theme_color": "#1c1917",
        "icons": [{ "src": "/assets/icon.svg", "sizes": "any", "type": "image/svg+xml", "purpose": "any" }]
    });
    let manifest = serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())? + "\n";
    write(app, "public/manifest.webmanifest", &manifest)?;
    write(app, "public/icon.svg", ICON)?;
    write(app, "views/offline.chy.rs", OFFLINE)?;
    change(app, LAYOUT, with_manifest)?;
    if !std::fs::read_to_string(app.join(LAYOUT)).is_ok_and(|l| l.contains("rel=\"manifest\"")) {
        println!("  add to the <head> of your layout: <link rel=\"manifest\" href=\"/assets/manifest.webmanifest\">");
    }
    Ok(())
}

/// The layout with the tags for search engines.
fn with_seo(layout: &str) -> Option<String> {
    let end = layout.find("</head>")?;
    if layout.contains("seo(") {
        return None;
    }
    let (open, close) = ("{% block title %}", "{% endblock %}");
    let title = layout[..end].find(open).map(|i| i + open.len()).and_then(|from| Some((from, from + layout[from..].find(close)?)));
    let plain = |t: &str| !t.contains(['{', '"', '\\', '<']);
    let (head, rest) = match title {
        Some((from, to)) if plain(&layout[from..to]) => {
            (format!("{}{{{{ seo_title(\"{}\") }}}}{}", &layout[..from], &layout[from..to], &layout[to..end]), &layout[end..])
        }
        _ => (layout[..end].to_string(), &layout[end..]),
    };
    Some(format!("{head}    {{% block seo %}}{{{{ seo() }}}}{{% endblock %}}\n{rest}"))
}

/// `src/routes/mod.rs` with the routes of `seo.rs`.
fn with_seo_routes(routes: &str) -> Option<String> {
    if routes.contains("mod seo;") {
        return None;
    }
    let (module, call) = ("mod web;\n", "    web::routes(route);\n");
    let routes = routes.replace("\r\n", "\n");
    (routes.contains(module) && routes.contains(call))
        .then(|| routes.replacen(module, "mod seo;\nmod web;\n", 1).replacen(call, "    seo::routes(route);\n    web::routes(route);\n", 1))
}

/// Tags for search engines and link previews, `sitemap.xml` and `robots.txt`.
pub fn add_seo(app: &Path) -> CliResult {
    write(app, "src/routes/seo.rs", SEO)?;
    change(app, "src/routes/mod.rs", with_seo_routes)?;
    change(app, LAYOUT, with_seo)?;
    let has = |file: &str, text: &str| std::fs::read_to_string(app.join(file)).is_ok_and(|s| s.contains(text));
    if !has("src/routes/mod.rs", "seo::routes(route)") {
        println!("  add to src/routes/mod.rs: `mod seo;`, and `seo::routes(route);` in `routes`");
    }
    if !has(LAYOUT, "seo(") {
        println!("  add to the <head> of your layout: {{{{ seo() }}}}");
    }
    println!("  1. set APP_URL in .env on your server, e.g. APP_URL=https://example.com");
    println!("  2. add your pages to the sitemap in src/routes/seo.rs");
    println!("  3. describe a page: view(\"home\", data! {{ }}).seo(\"Title\", \"Description\", \"/assets/image.jpg\")");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seo_is_added_once() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path();
        for folder in ["views/layouts", "src/routes"] {
            std::fs::create_dir_all(app.join(folder)).unwrap();
        }
        std::fs::write(app.join(LAYOUT), "<html><head>\n    <title>{% block title %}Home{% endblock %} · shop</title>\n</head><body></body></html>").unwrap();
        std::fs::write(app.join("src/routes/mod.rs"), include_str!("../starter/src/routes/mod.rs")).unwrap();
        for _ in 0..2 {
            add_seo(app).unwrap();
        }
        let read = |name: &str| std::fs::read_to_string(app.join(name)).unwrap();
        let layout = read(LAYOUT);
        assert_eq!(
            layout,
            "<html><head>\n    <title>{% block title %}{{ seo_title(\"Home\") }}{% endblock %} · shop</title>\n    {% block seo %}{{ seo() }}{% endblock %}\n</head><body></body></html>"
        );
        let routes = read("src/routes/mod.rs");
        assert!(routes.contains("mod seo;\nmod web;") && routes.contains("    seo::routes(route);\n    web::routes(route);"), "{routes}");
        assert!(read("src/routes/seo.rs").contains("seo::robots"));
        assert_eq!(with_seo("<head><title>{% block title %}{{ x }}{% endblock %}</title></head>").unwrap().matches("seo_title").count(), 0);
        assert!(with_seo("<p>part</p>").is_none());
    }

    #[test]
    fn adds_files_once_and_keeps_changes() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path();
        std::fs::create_dir_all(app.join("views/layouts")).unwrap();
        std::fs::create_dir_all(app.join("style")).unwrap();
        std::fs::write(app.join(LAYOUT), "<!doctype html>\n<html lang=\"en\">\n<head>\n</head>\n<body></body></html>\n").unwrap();
        std::fs::write(app.join("style/app.css"), "@import \"tailwindcss\";\n@source \"../views\";\nbody { margin: 0 }\n").unwrap();
        for _ in 0..2 {
            add_ui(app).unwrap();
            add_pwa(app, "shop").unwrap();
        }
        let read = |name: &str| std::fs::read_to_string(app.join(name)).unwrap();
        let layout = read(LAYOUT);
        assert!(layout.contains("<html lang=\"en\" data-theme=\"{{ theme }}\">"), "{layout}");
        assert_eq!(layout.matches("rel=\"manifest\"").count(), 1, "{layout}");
        let css = read("style/app.css");
        assert_eq!(css.matches("@custom-variant dark").count(), 1);
        assert!(css.starts_with("@import \"tailwindcss\";\n\n@custom-variant") && css.contains("body { margin: 0 }"), "{css}");
        assert!(read("public/manifest.webmanifest").contains("\"name\": \"shop\""));
        std::fs::write(app.join("views/components/ui.chy.rs"), "mine").unwrap();
        add_ui(app).unwrap();
        assert_eq!(read("views/components/ui.chy.rs"), "mine");
    }

    /// Every component renders.
    #[test]
    fn the_kit_renders() {
        let dir = tempfile::tempdir().unwrap();
        add_ui(dir.path()).unwrap();
        std::fs::write(
            dir.path().join("views/all.chy.rs"),
            r##"{% import "components.ui" as ui %}
{{ ui.button("Save") }}{{ ui.button("New", open="#new") }}{{ ui.link_button("Go", "/go", look="ghost") }}
{{ ui.field("title", "Title", value="A \"b\"") }}{{ ui.field("password", "Password", type="password", value="secret") }}{{ ui.textarea("body", "Body") }}
{{ ui.select("kind", "Kind", [[1, "One"], [2, "Two"]], value=2) }}{{ ui.search("#list") }}
{% call ui.card("Card") %}<p>in card</p>{% endcall %}{{ ui.badge("New", color="green") }}{{ ui.alert("Careful", color="red") }}
{% call ui.modal("new", "New post") %}<p>in modal</p>{% endcall %}
{% call ui.dropdown("Menu") %}{{ ui.menu_link("Home", "/") }}{% endcall %}
{{ ui.tabs([["#one", "One"], ["#two", "Two"]]) }}
{% call ui.table(["Name"]) %}<tbody><tr><td>x</td></tr></tbody>{% endcall %}
{{ ui.pagination(page, update="#list") }}{{ ui.load_more(page, "#list") }}{{ ui.skeleton() }}{{ ui.theme_toggle() }}"##,
        )
        .unwrap();
        let page = serde_json::json!({ "current_page": 2, "last_page": 3 });
        let html = chyabrung_core::Views::new(dir.path().join("views")).render("all", serde_json::json!({ "page": page })).unwrap();
        for part in [
            "<button type=\"submit\"", "type=\"button\" data-open=\"#new\"", "value=\"A &quot;b&quot;\"", "<option value=\"2\" selected>", "data-search=\"#list\"",
            "<p>in card</p>", "<dialog id=\"new\"", "<p>in modal</p>", "<details data-menu", "aria-controls=\"two\"", "<td>x</td>",
            "page=3\" data-append=\"#list\" data-load", "Page 2 of 3", "data-theme-toggle",
        ] {
            assert!(html.contains(part), "no {part} in {html}");
        }
        assert!(!html.contains("secret") && !html.contains("&lt;"), "{html}");
        assert!(html.contains("bg-stone-900 text-white"), "looks are in the classes: {html}");
    }
}
