//! The Chyabrung website: a home page, and `docs/*.md` as pages with a
//! sidebar (from `docs/nav.toml`), an outline and highlighted code.
//!
//! It is a Chyabrung app: the pages are in `views/`, and what they do in the
//! browser is in their Rust scripts. Markdown is read on every request, so
//! edits show up on refresh.

pub mod highlight;

use chyabrung::prelude::*;
use chyabrung::view::Value;
use highlight::{escape, highlight_lines};
use pulldown_cmark::{
    html, CodeBlockKind, CowStr, Event as Markdown, HeadingLevel, Options, Parser, Tag, TagEnd,
};
use std::path::PathBuf;
use std::sync::Arc;

/// The page `/docs` opens.
const FIRST_PAGE: &str = "getting-started";

/// Where the website is.
const URL: &str = "https://chyabrung.com";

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
}

/// A rendered Markdown document.
#[derive(Debug, Clone, Default, Serialize)]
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

fn rewrite_link(dest: &str) -> Option<String> {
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
        return Some(format!(
            "/docs/{}/{frag}",
            if stem == "README" { FIRST_PAGE } else { stem }
        ));
    }
    if let Some(asset) = path.strip_prefix("assets/") {
        return Some(format!("/docs/assets/{asset}{frag}"));
    }
    None
}

const COPY_BUTTON: &str = r#"<button class="copy" type="button" aria-label="Copy code" title="Copy"><svg class="icon-copy" viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.6"><rect x="9" y="9" width="11" height="11" rx="2"/><path d="M5 15V6a2 2 0 0 1 2-2h9"/></svg><svg class="icon-done" viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M5 12.5l4.5 4.5L19 7.5"/></svg></button>"#;

fn code_block(code: &str, lang: &str) -> String {
    let lines = highlight_lines(code, lang);
    let body: String = lines
        .iter()
        .map(|l| format!("<span class=\"line\">{l}\n</span>"))
        .collect();
    let label = if lang.is_empty() {
        String::new()
    } else {
        format!("<span class=\"lang\">{}</span>", escape(lang))
    };
    let numbered = if lines.len() > 1 { "numbered" } else { "" };
    format!("<div class=\"code\">{label}{COPY_BUTTON}<pre><code class=\"{numbered}\">{body}</code></pre></div>\n")
}

/// Render Markdown.
pub fn render_markdown(md: &str) -> Doc {
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let events: Vec<Markdown> = Parser::new_ext(md, opts).collect();
    let mut out: Vec<Markdown> = Vec::with_capacity(events.len());
    let mut doc = Doc::default();
    let mut used: Vec<String> = Vec::new();
    let mut i = 0;
    let mut in_first_para = false;
    while i < events.len() {
        match &events[i] {
            Markdown::Start(Tag::Heading { level, .. }) => {
                let level = *level;
                let mut inner = Vec::new();
                let mut text = String::new();
                i += 1;
                while i < events.len() && !matches!(events[i], Markdown::End(TagEnd::Heading(_))) {
                    if let Markdown::Text(t) | Markdown::Code(t) = &events[i] {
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
                    out.push(Markdown::Html(CowStr::from(format!(
                        "<h{n} id=\"{id}\"><a class=\"anchor\" href=\"#{id}\">{inner_html}</a></h{n}>\n"
                    ))));
                }
            }
            Markdown::Start(Tag::CodeBlock(kind)) => {
                let lang = match kind {
                    CodeBlockKind::Fenced(l) => {
                        l.split([',', ' ']).next().unwrap_or("").to_string()
                    }
                    CodeBlockKind::Indented => String::new(),
                };
                let mut code = String::new();
                i += 1;
                while i < events.len() && !matches!(events[i], Markdown::End(TagEnd::CodeBlock)) {
                    if let Markdown::Text(t) = &events[i] {
                        code.push_str(t);
                    }
                    i += 1;
                }
                out.push(Markdown::Html(CowStr::from(code_block(&code, &lang))));
            }
            Markdown::Start(Tag::Link {
                link_type,
                dest_url,
                title,
                id,
            }) => {
                let dest = rewrite_link(dest_url)
                    .map(CowStr::from)
                    .unwrap_or_else(|| dest_url.clone());
                out.push(Markdown::Start(Tag::Link {
                    link_type: *link_type,
                    dest_url: dest,
                    title: title.clone(),
                    id: id.clone(),
                }));
            }
            Markdown::Start(Tag::Image {
                link_type,
                dest_url,
                title,
                id,
            }) => {
                let dest = rewrite_link(dest_url)
                    .map(CowStr::from)
                    .unwrap_or_else(|| dest_url.clone());
                out.push(Markdown::Start(Tag::Image {
                    link_type: *link_type,
                    dest_url: dest,
                    title: title.clone(),
                    id: id.clone(),
                }));
            }
            Markdown::Start(Tag::Table(_)) => {
                out.push(Markdown::Html(CowStr::from("<div class=\"table\">")));
                out.push(events[i].clone());
            }
            Markdown::End(TagEnd::Table) => {
                out.push(events[i].clone());
                out.push(Markdown::Html(CowStr::from("</div>")));
            }
            Markdown::Start(Tag::Paragraph) if doc.summary.is_empty() => {
                in_first_para = true;
                out.push(events[i].clone());
            }
            Markdown::End(TagEnd::Paragraph) => {
                in_first_para = false;
                out.push(events[i].clone());
            }
            Markdown::SoftBreak | Markdown::HardBreak if in_first_para => {
                doc.summary.push(' ');
                out.push(events[i].clone());
            }
            Markdown::Text(t) | Markdown::Code(t) if in_first_para => {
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

/// A link to a page.
#[derive(Debug, Clone, Serialize)]
struct PageLink {
    slug: String,
    title: String,
}

/// A sidebar section with the titles of its pages.
#[derive(Debug, Serialize)]
struct Menu {
    title: String,
    pages: Vec<PageLink>,
    /// Whether it has the page that is shown.
    open: bool,
}

impl Site {
    /// A site over `dir`.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// The sidebar sections.
    pub fn nav(&self) -> Result<Vec<Section>> {
        let failed = |e: &dyn std::fmt::Display| Error::internal(format!("docs/nav.toml: {e}"));
        let raw = std::fs::read_to_string(self.dir.join("nav.toml")).map_err(|e| failed(&e))?;
        let nav: NavFile = toml::from_str(&raw).map_err(|e| failed(&e))?;
        Ok(nav.section)
    }

    /// The addresses of all pages, for the static export.
    pub fn paths(&self) -> Result<Vec<String>> {
        let pages = self
            .nav()?
            .into_iter()
            .flat_map(|s| s.pages)
            .flat_map(|slug| [format!("/docs/{slug}"), format!("/docs/{slug}.md")]);
        Ok(["/", "/docs", "/llms.txt", "/llms-full.txt", "/skill.md"]
            .map(String::from)
            .into_iter()
            .chain(pages)
            .collect())
    }

    /// The list of all pages, for AI agents: `/llms.txt`.
    fn llms(&self) -> Result<String> {
        let mut out = format!(
            "# Chyabrung\n\n> Chyabrung is a fullstack web framework for Rust: routing, HTML views, models, \
             login, jobs and deployment in one crate.\n\nHow to build an app with it: {URL}/skill.md\n\
             All pages in one file: {URL}/llms-full.txt\n"
        );
        for section in self.nav()? {
            out += &format!("\n## {}\n\n", section.title);
            for slug in &section.pages {
                let doc = render_markdown(&self.read(slug).unwrap_or_default());
                out += &format!("- [{}]({URL}/docs/{slug}.md): {}\n", doc.title, doc.summary);
            }
        }
        Ok(out)
    }

    /// All pages in one text, each after a line with its name: `/llms-full.txt`.
    /// `chy mcp` reads it.
    fn llms_full(&self) -> Result<String> {
        let mut out = String::new();
        for slug in self.nav()?.into_iter().flat_map(|s| s.pages) {
            let text = self.read(&slug).unwrap_or_default().replace("\r\n", "\n");
            out += &format!("<!-- page: {slug} -->\n{}\n\n", text.trim());
        }
        Ok(out)
    }

    fn read(&self, slug: &str) -> Option<String> {
        if slug.is_empty()
            || !slug
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return None;
        }
        std::fs::read_to_string(self.dir.join(format!("{slug}.md"))).ok()
    }

    fn link(&self, slug: &str) -> PageLink {
        let title = self.read(slug).and_then(|md| {
            md.lines()
                .find_map(|l| l.strip_prefix("# ").map(|t| t.replace('`', "")))
        });
        PageLink {
            slug: slug.to_string(),
            title: title.unwrap_or_else(|| slug.replace('-', " ")),
        }
    }

    fn page(&self, slug: &str) -> Result<View> {
        let md = self
            .read(slug)
            .ok_or_else(|| Error::not_found(format!("No documentation page `{slug}`")))?;
        let doc = render_markdown(&md);
        let sections: Vec<Menu> = self
            .nav()?
            .into_iter()
            .map(|s| Menu {
                open: s.pages.iter().any(|p| p == slug),
                pages: s.pages.iter().map(|p| self.link(p)).collect(),
                title: s.title,
            })
            .collect();
        let order: Vec<&PageLink> = sections.iter().flat_map(|s| &s.pages).collect();
        let at = order.iter().position(|p| p.slug == slug);
        let previous = at.and_then(|i| i.checked_sub(1)).map(|i| order[i].clone());
        let next = at.and_then(|i| order.get(i + 1)).map(|p| (*p).clone());
        Ok(view(
            "docs.page",
            data! { slug, doc, sections, previous, next },
        ))
    }
}

/// `/docs/routing`, and the same page as Markdown at `/docs/routing.md`.
async fn page(Path(slug): Path<String>, State(site): State<Arc<Site>>) -> Result<Response> {
    let Some(slug) = slug.strip_suffix(".md") else {
        return Ok(site.page(&slug)?.into_response());
    };
    let text = site
        .read(slug)
        .ok_or_else(|| Error::not_found(format!("No documentation page `{slug}`")))?;
    Ok(markdown(text))
}

fn markdown(text: String) -> Response {
    ([("content-type", "text/markdown; charset=utf-8")], text).into_response()
}

/// The website, with the documentation in the folder `docs`.
pub fn app(docs: PathBuf) -> App {
    let assets = docs.join("assets");
    let code = |text: String, lang: String| {
        Value::from_safe_string(code_block(text.trim_matches('\n'), &lang))
    };
    App::new()
        .state(Arc::new(Site::new(docs)))
        .views(
            Views::new(concat!(env!("CARGO_MANIFEST_DIR"), "/views"))
                .share("version", env!("CARGO_PKG_VERSION"))
                .filter("code", code),
        )
        .routes(|route| {
            route.view("/", "home");
            // A page rather than a redirect, so that it can be saved as a file.
            route.get("/docs", || async {
                view("docs.start", data! { first: FIRST_PAGE })
            });
            route.get("/docs/{slug}", page);
            route.get("/llms.txt", |State(site): State<Arc<Site>>| async move {
                site.llms()
            });
            route.get(
                "/llms-full.txt",
                |State(site): State<Arc<Site>>| async move { site.llms_full() },
            );
            route.get("/skill.md", || async {
                markdown(include_str!("../skill.md").replace("\r\n", "\n"))
            });
        })
        .static_files("/assets", concat!(env!("CARGO_MANIFEST_DIR"), "/public"))
        .static_files("/docs/assets", assets)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOCS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../docs");

    #[test]
    fn headings_toc_links_and_code() {
        let md = "# Routing\n\nIntro with `code`\nand a [link](middleware.md#built-in) and [home](README.md).\n\n## Path parameters\n\n### Path parameters\n\n```rust\nlet x = 1;\nlet y = 2;\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n";
        let d = render_markdown(md);
        assert_eq!(d.title, "Routing");
        assert_eq!(
            d.toc,
            vec![
                (2, "path-parameters".into(), "Path parameters".into()),
                (3, "path-parameters-2".into(), "Path parameters".into())
            ]
        );
        assert!(d.html.contains("href=\"/docs/middleware/#built-in\""));
        assert!(d.html.contains("href=\"/docs/getting-started/\""));
        assert!(d.html.contains("<code class=\"numbered\">"));
        assert!(d.html.contains("<div class=\"table\"><table>"));
        assert!(d.summary.starts_with("Intro with code and a link"));
    }

    #[test]
    fn slugs() {
        assert_eq!(slugify("The `chy` CLI"), "the-chy-cli");
        assert_eq!(
            slugify("Migrations, seeders & factories"),
            "migrations-seeders-factories"
        );
    }

    #[tokio::test]
    async fn every_page_renders_and_every_link_works() {
        let site = Site::new(DOCS);
        let paths = site.paths().unwrap();
        let out = tempfile::tempdir().unwrap();
        chyabrung::ssg::export(
            &app(DOCS.into()).into_service().unwrap(),
            &paths,
            out.path(),
        )
        .await
        .unwrap();
        let file = |name: &str| std::fs::read_to_string(out.path().join(name)).unwrap();
        assert!(file("llms.txt").contains("](https://chyabrung.com/docs/routing.md): "));
        assert!(file("llms-full.txt").contains("<!-- page: routing -->\n# Routing\n"));
        assert!(file("docs/routing.md").starts_with("# Routing"));
        let skill = file("skill.md");
        assert!(skill.starts_with("---\nname: chyabrung\n"));
        for link in skill.split("https://chyabrung.com/docs/").skip(1) {
            let slug = link.split(".md").next().unwrap();
            assert!(
                slug == "<page>" || paths.contains(&format!("/docs/{slug}")),
                "skill.md: {slug}"
            );
        }
        for path in paths
            .iter()
            .filter(|p| !p.ends_with(".md") && !p.ends_with(".txt"))
        {
            let html =
                std::fs::read_to_string(chyabrung::ssg::output_path(out.path(), path)).unwrap();
            if let Some(slug) = path.strip_prefix("/docs/") {
                assert_eq!(
                    html.matches("aria-current=\"page\"").count(),
                    1,
                    "{slug}: active link"
                );
                assert!(!html.contains("Edit this page") && !html.contains("View as Markdown"), "{slug}");
            }
            for link in html.split("href=\"/docs/").skip(1) {
                let link = link.split(['"', '#', '?']).next().unwrap();
                let known = link.starts_with("assets/")
                    || paths.contains(&format!("/docs/{}", link.trim_end_matches('/')));
                assert!(
                    known,
                    "{path} links to /docs/{link}, which is not in nav.toml"
                );
            }
        }
        assert!(site.page("../Cargo").is_err());
        assert!(site.page("nope").is_err());
    }
}
