//! The Chyabrung documentation website.
//!
//! Renders `docs/*.md` into pages with a sectioned sidebar (from
//! `docs/nav.toml`), an "On this page" outline, highlighted code blocks with
//! line numbers and a copy button, and previous/next links. Pages are read on
//! every request, so edits show up on refresh. [`export`] writes a static site.

pub mod highlight;

use highlight::{escape, highlight_lines};
use pulldown_cmark::{html, CodeBlockKind, CowStr, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use std::path::{Path, PathBuf};

/// The stylesheet.
pub const CSS: &str = include_str!("site.css");
/// The client script (copy buttons, sidebar search, theme, mobile menu).
pub const JS: &str = include_str!("site.js");
/// The logo, simplified for small sizes.
pub const FAVICON: &str = include_str!("../../docs/assets/favicon.svg");

/// A sidebar section.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct Section {
    /// Section title.
    pub title: String,
    /// Page slugs (file names without `.md`).
    pub pages: Vec<String>,
}

#[derive(Debug, Clone, serde::Deserialize)]
struct NavFile {
    section: Vec<Section>,
}

/// The documentation site.
#[derive(Debug, Clone)]
pub struct Site {
    /// Folder with the Markdown files and `nav.toml`.
    pub dir: PathBuf,
    /// URL prefix when hosted under a sub-path (e.g. `/chyabrung`), or empty.
    pub base: String,
    /// "Edit this page" link prefix.
    pub edit_url: String,
}

/// A rendered Markdown document.
#[derive(Debug, Clone, Default)]
pub struct Doc {
    /// The first `# heading`.
    pub title: String,
    /// Body HTML (without the first heading).
    pub html: String,
    /// `(level, id, text)` for `##` and `###` headings.
    pub toc: Vec<(u8, String, String)>,
    /// First paragraph as plain text (for the meta description).
    pub summary: String,
}

/// A URL-friendly id for a heading.
pub fn slugify(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        } else if (c == ' ' || c == '-' || c == '_') && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').to_string()
}

fn rewrite_link(dest: &str, base: &str) -> Option<String> {
    if dest.contains("://") || dest.starts_with('#') || dest.starts_with("mailto:") {
        return None;
    }
    let (path, frag) = match dest.split_once('#') {
        Some((p, f)) => (p, format!("#{f}")),
        None => (dest, String::new()),
    };
    if let Some(stem) = path.strip_suffix(".md") {
        let stem = stem.trim_start_matches("./");
        if stem.contains('/') {
            return None; // links outside docs/ (e.g. ../README.md) are left alone
        }
        return Some(if stem == "README" { format!("{base}/docs{frag}") } else { format!("{base}/docs/{stem}{frag}") });
    }
    if let Some(asset) = path.strip_prefix("assets/") {
        return Some(format!("{base}/docs/assets/{asset}{frag}"));
    }
    None
}

fn code_block(code: &str, lang: &str) -> String {
    let lines = highlight_lines(code, lang);
    let body: String = lines.iter().map(|l| format!("<span class=\"line\">{l}\n</span>")).collect();
    let label = if lang.is_empty() { String::new() } else { format!("<span class=\"lang\">{}</span>", escape(lang)) };
    format!(
        "<div class=\"code\">{label}<button class=\"copy\" type=\"button\" aria-label=\"Copy code\" title=\"Copy\">\
         <svg viewBox=\"0 0 24 24\" width=\"16\" height=\"16\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.6\"><rect x=\"9\" y=\"9\" width=\"11\" height=\"11\" rx=\"2\"/><path d=\"M5 15V6a2 2 0 0 1 2-2h9\"/></svg>\
         </button><pre><code class=\"{}\">{body}</code></pre></div>\n",
        if lines.len() > 1 { "numbered" } else { "" }
    )
}

/// Render Markdown.
pub fn render_markdown(md: &str, base: &str) -> Doc {
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let events: Vec<Event> = Parser::new_ext(md, opts).collect();
    let mut out: Vec<Event> = Vec::with_capacity(events.len());
    let mut doc = Doc::default();
    let mut used: Vec<String> = Vec::new();
    let mut i = 0;
    let mut in_first_para = false;
    while i < events.len() {
        match &events[i] {
            Event::Start(Tag::Heading { level, .. }) => {
                let level = *level;
                let mut inner = Vec::new();
                let mut text = String::new();
                i += 1;
                while i < events.len() && !matches!(events[i], Event::End(TagEnd::Heading(_))) {
                    if let Event::Text(t) | Event::Code(t) = &events[i] {
                        text.push_str(t);
                    }
                    inner.push(events[i].clone());
                    i += 1;
                }
                let mut inner_html = String::new();
                html::push_html(&mut inner_html, inner.into_iter());
                if level == HeadingLevel::H1 && doc.title.is_empty() {
                    doc.title = text;
                } else {
                    let n = match level {
                        HeadingLevel::H1 => 1,
                        HeadingLevel::H2 => 2,
                        HeadingLevel::H3 => 3,
                        HeadingLevel::H4 => 4,
                        HeadingLevel::H5 => 5,
                        HeadingLevel::H6 => 6,
                    };
                    let mut id = slugify(&text);
                    let base_id = id.clone();
                    let mut k = 2;
                    while used.contains(&id) {
                        id = format!("{base_id}-{k}");
                        k += 1;
                    }
                    used.push(id.clone());
                    if n == 2 || n == 3 {
                        doc.toc.push((n, id.clone(), text));
                    }
                    out.push(Event::Html(CowStr::from(format!(
                        "<h{n} id=\"{id}\"><a class=\"anchor\" href=\"#{id}\">{inner_html}</a></h{n}>\n"
                    ))));
                }
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                let lang = match kind {
                    CodeBlockKind::Fenced(l) => l.split([',', ' ']).next().unwrap_or("").to_string(),
                    CodeBlockKind::Indented => String::new(),
                };
                let mut code = String::new();
                i += 1;
                while i < events.len() && !matches!(events[i], Event::End(TagEnd::CodeBlock)) {
                    if let Event::Text(t) = &events[i] {
                        code.push_str(t);
                    }
                    i += 1;
                }
                out.push(Event::Html(CowStr::from(code_block(&code, &lang))));
            }
            Event::Start(Tag::Link { link_type, dest_url, title, id }) => {
                let dest = rewrite_link(dest_url, base).map(CowStr::from).unwrap_or_else(|| dest_url.clone());
                out.push(Event::Start(Tag::Link { link_type: *link_type, dest_url: dest, title: title.clone(), id: id.clone() }));
            }
            Event::Start(Tag::Image { link_type, dest_url, title, id }) => {
                let dest = rewrite_link(dest_url, base).map(CowStr::from).unwrap_or_else(|| dest_url.clone());
                out.push(Event::Start(Tag::Image { link_type: *link_type, dest_url: dest, title: title.clone(), id: id.clone() }));
            }
            Event::Start(Tag::Table(_)) => {
                out.push(Event::Html(CowStr::from("<div class=\"table\">")));
                out.push(events[i].clone());
            }
            Event::End(TagEnd::Table) => {
                out.push(events[i].clone());
                out.push(Event::Html(CowStr::from("</div>")));
            }
            Event::Start(Tag::Paragraph) if doc.summary.is_empty() => {
                in_first_para = true;
                out.push(events[i].clone());
            }
            Event::End(TagEnd::Paragraph) => {
                in_first_para = false;
                out.push(events[i].clone());
            }
            Event::Text(t) | Event::Code(t) if in_first_para => {
                doc.summary.push_str(t);
                out.push(events[i].clone());
            }
            other => out.push(other.clone()),
        }
        i += 1;
    }
    html::push_html(&mut doc.html, out.into_iter());
    doc
}

impl Site {
    /// A site over `dir`.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            base: String::new(),
            edit_url: "https://github.com/Chyabrung/chyabrung/edit/main/docs/".into(),
        }
    }

    /// The sidebar sections.
    pub fn nav(&self) -> Result<Vec<Section>, String> {
        let raw = std::fs::read_to_string(self.dir.join("nav.toml")).map_err(|e| format!("docs/nav.toml: {e}"))?;
        let nav: NavFile = toml::from_str(&raw).map_err(|e| format!("docs/nav.toml: {e}"))?;
        Ok(nav.section)
    }

    fn slugs(&self) -> Result<Vec<String>, String> {
        Ok(self.nav()?.into_iter().flat_map(|s| s.pages).collect())
    }

    fn read(&self, slug: &str) -> Option<String> {
        if slug.is_empty() || !slug.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            return None;
        }
        std::fs::read_to_string(self.dir.join(format!("{slug}.md"))).ok()
    }

    fn title_of(&self, slug: &str) -> String {
        self.read(slug)
            .and_then(|md| md.lines().find_map(|l| l.strip_prefix("# ").map(str::to_owned)))
            .map(|t| t.replace('`', ""))
            .unwrap_or_else(|| slug.replace('-', " "))
    }

    /// The first page in the navigation.
    pub fn home(&self) -> String {
        let slugs = self.slugs().unwrap_or_default();
        if slugs.iter().any(|p| p == "getting-started") {
            return "getting-started".into();
        }
        slugs.into_iter().next().unwrap_or_else(|| "getting-started".into())
    }

    /// Render a page, or `None` if it doesn't exist.
    pub fn page(&self, slug: &str) -> Option<String> {
        let md = self.read(slug)?;
        let doc = render_markdown(&md, &self.base);
        let nav = self.nav().unwrap_or_default();
        let order: Vec<String> = nav.iter().flat_map(|s| s.pages.clone()).collect();
        let pos = order.iter().position(|p| p == slug);
        let prev = pos.and_then(|p| p.checked_sub(1)).and_then(|p| order.get(p));
        let next = pos.and_then(|p| order.get(p + 1));
        Some(self.layout(slug, &doc, &nav, prev.map(String::as_str), next.map(String::as_str)))
    }

    fn sidebar(&self, current: &str, nav: &[Section]) -> String {
        let b = &self.base;
        let mut s = String::new();
        for section in nav {
            let open = section.pages.iter().any(|p| p == current);
            s.push_str(&format!(
                "<details class=\"section\"{}><summary>{}<svg class=\"chev\" viewBox=\"0 0 20 20\" width=\"14\" height=\"14\"><path d=\"M7 5l6 5-6 5\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.6\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/></svg></summary><ul>",
                if open { " open" } else { "" },
                escape(&section.title)
            ));
            for p in &section.pages {
                let active = p == current;
                s.push_str(&format!(
                    "<li><a href=\"{b}/docs/{p}\"{}>{}</a></li>",
                    if active { " class=\"active\" aria-current=\"page\"" } else { "" },
                    escape(&self.title_of(p))
                ));
            }
            s.push_str("</ul></details>");
        }
        s
    }

    fn layout(&self, slug: &str, doc: &Doc, nav: &[Section], prev: Option<&str>, next: Option<&str>) -> String {
        let b = &self.base;
        let toc: String = doc
            .toc
            .iter()
            .map(|(lvl, id, text)| format!("<li class=\"l{lvl}\"><a href=\"#{id}\">{}</a></li>", escape(text)))
            .collect();
        let toc_block = if doc.toc.len() > 1 {
            format!("<aside class=\"toc\"><p class=\"toc-title\">On this page</p><ul>{toc}</ul></aside>")
        } else {
            String::new()
        };
        let pager = {
            let link = |slug: Option<&str>, dir: &str| match slug {
                Some(p) => format!(
                    "<a class=\"{dir}\" href=\"{b}/docs/{p}\"><span>{}</span>{}</a>",
                    if dir == "prev" { "Previous" } else { "Next" },
                    escape(&self.title_of(p))
                ),
                None => "<span></span>".into(),
            };
            format!("<nav class=\"pager\">{}{}</nav>", link(prev, "prev"), link(next, "next"))
        };
        let description: String = doc.summary.chars().take(160).collect();
        format!(
            r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title} · Chyabrung</title>
<meta name="description" content="{description}">
<link rel="icon" href="{b}/_docs/favicon.svg" type="image/svg+xml">
<link rel="stylesheet" href="{b}/_docs/site.css">
<script>try{{var t=localStorage.getItem('chy-theme');if(t)document.documentElement.dataset.theme=t}}catch(e){{}}</script>
</head>
<body>
<header class="topbar">
  <button class="menu" type="button" aria-label="Open navigation"><svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"><path d="M4 7h16M4 12h16M4 17h16"/></svg></button>
  <a class="brand" href="{b}/docs"><img class="mark" src="{b}/_docs/favicon.svg" alt="" width="28" height="28">Chyabrung<span class="version">0.1</span></a>
  <div class="search"><svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"><circle cx="11" cy="11" r="6.5"/><path d="M20 20l-4-4"/></svg><input type="search" placeholder="Search docs" aria-label="Search documentation"><kbd>/</kbd></div>
  <nav class="links">
    <a href="https://github.com/Chyabrung/chyabrung" rel="noopener">GitHub</a>
    <button class="theme" type="button" aria-label="Toggle dark mode"><svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"><path d="M20 14.5A8 8 0 0 1 9.5 4 8 8 0 1 0 20 14.5z"/></svg></button>
  </nav>
</header>
<div class="shell">
  <nav class="sidebar" aria-label="Documentation">{sidebar}<p class="no-results" hidden>No pages match.</p></nav>
  <main class="content">
    <article class="doc">
      <h1>{title_html}</h1>
      {body}
      {pager}
      <p class="edit"><a href="{edit}{slug}.md" rel="noopener">Edit this page</a></p>
    </article>
    {toc_block}
  </main>
</div>
<div class="scrim" hidden></div>
<script src="{b}/_docs/site.js" defer></script>
</body>
</html>
"##,
            title = escape(&doc.title.replace('`', "")),
            title_html = escape(&doc.title).replace("`", ""),
            description = escape(&description),
            sidebar = self.sidebar(slug, nav),
            body = doc.html,
            edit = self.edit_url,
        )
    }
}

/// Write the whole site to `out`: `docs/<page>/index.html`, assets, CSS and JS.
pub fn export(site: &Site, out: &Path) -> Result<Vec<PathBuf>, String> {
    let mut written = Vec::new();
    let write = |path: PathBuf, content: &str, written: &mut Vec<PathBuf>| -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(&path, content).map_err(|e| format!("{}: {e}", path.display()))?;
        written.push(path);
        Ok(())
    };
    for slug in site.slugs()? {
        let html = site.page(&slug).ok_or_else(|| format!("docs/{slug}.md is listed in nav.toml but missing"))?;
        write(out.join("docs").join(&slug).join("index.html"), &html, &mut written)?;
    }
    let home = format!("{}/docs/{}", site.base, site.home());
    let redirect = format!("<!doctype html><meta charset=\"utf-8\"><meta http-equiv=\"refresh\" content=\"0; url={home}\"><link rel=\"canonical\" href=\"{home}\"><a href=\"{home}\">Chyabrung documentation</a>");
    write(out.join("index.html"), &redirect, &mut written)?;
    write(out.join("docs").join("index.html"), &redirect, &mut written)?;
    write(out.join("_docs").join("site.css"), CSS, &mut written)?;
    write(out.join("_docs").join("site.js"), JS, &mut written)?;
    write(out.join("_docs").join("favicon.svg"), FAVICON, &mut written)?;
    let assets = site.dir.join("assets");
    if let Ok(entries) = std::fs::read_dir(&assets) {
        for e in entries.flatten() {
            let target = out.join("docs").join("assets").join(e.file_name());
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            std::fs::copy(e.path(), &target).map_err(|err| err.to_string())?;
            written.push(target);
        }
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headings_toc_links_and_code() {
        let md = "# Routing\n\nIntro with `code` and a [link](middleware.md#built-in) and [home](README.md).\n\n## Path parameters\n\n### Path parameters\n\n```rust\nlet x = 1;\nlet y = 2;\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n";
        let d = render_markdown(md, "");
        assert_eq!(d.title, "Routing");
        assert_eq!(d.toc, vec![(2, "path-parameters".into(), "Path parameters".into()), (3, "path-parameters-2".into(), "Path parameters".into())]);
        assert!(d.html.contains("href=\"/docs/middleware#built-in\""));
        assert!(d.html.contains("href=\"/docs\""));
        assert!(d.html.contains("<code class=\"numbered\">"));
        assert!(d.html.contains("<div class=\"table\"><table>"));
        assert!(d.summary.starts_with("Intro with code"));
        let d = render_markdown("[x](routing.md)", "/chyabrung");
        assert!(d.html.contains("href=\"/chyabrung/docs/routing\""));
    }

    #[test]
    fn slugs() {
        assert_eq!(slugify("The `chy` CLI"), "the-chy-cli");
        assert_eq!(slugify("Migrations, seeders & factories"), "migrations-seeders-factories");
    }

    #[test]
    fn renders_real_docs_and_exports() {
        let site = Site::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../docs"));
        for slug in site.slugs().unwrap() {
            let html = site.page(&slug).unwrap_or_else(|| panic!("missing docs/{slug}.md"));
            assert!(html.contains("class=\"active\""), "{slug}: active link");
        }
        assert!(site.page("../Cargo").is_none());
        assert!(site.page("nope").is_none());
        let out = tempfile::tempdir().unwrap();
        let files = export(&site, out.path()).unwrap();
        assert!(files.iter().any(|f| f.ends_with("routing/index.html")));
        assert!(out.path().join("_docs/site.css").is_file());
        assert!(out.path().join("_docs/favicon.svg").is_file());
    }
}
