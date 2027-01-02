//! `chy check`: find mistakes in the views without opening every page.
//!
//! The app is started with `CHY_CHECK=1`, so its own filters, functions and
//! route names are known. It prints one JSON line and exits before binding a
//! port.

use crate::router::UrlFor;
use crate::view::Views;
use minijinja::{Environment, ErrorKind};
use regex::Regex;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Prefix of the line `chy check` looks for in the app's output.
pub const CHECK_MARKER: &str = "CHY_CHECK_JSON:";

/// Whether `chy routes` or `chy check` started the app, only to look at it: it
/// is not served, and nothing is written to the database.
pub fn only_looking() -> bool {
    // `chy schedule:run` starts a task (`run:<name>`), which may need the newest tables.
    ["CHY_ROUTES", "CHY_CHECK"].iter().any(|name| std::env::var_os(name).is_some())
        || std::env::var("CHY_SCHEDULE").is_ok_and(|asked| !asked.is_empty() && !asked.starts_with("run:"))
}

/// A mistake `chy check` found.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct Problem {
    /// The file, e.g. `views/posts/index.chy.rs`.
    pub file: String,
    /// The line, from 1.
    pub line: usize,
    /// What is wrong and how to fix it.
    pub message: String,
}

/// What `chy check` found.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Report {
    /// How many views were checked.
    pub views: usize,
    /// The mistakes, by file and line.
    pub problems: Vec<Problem>,
}

// ---- reading a view -----------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Name,
    Text,
    Sign,
}

#[derive(Debug, Clone)]
struct Token {
    kind: Kind,
    text: String,
    line: usize,
}

impl Token {
    fn is(&self, text: &str) -> bool {
        self.kind != Kind::Text && self.text == text
    }
}

/// One `{{ ... }}` or `{% ... %}`.
struct Tag {
    block: bool,
    tokens: Vec<Token>,
}

impl Tag {
    /// `extends` in `{% extends "layouts.app" %}`.
    fn keyword(&self) -> &str {
        match self.tokens.first() {
            Some(t) if self.block && t.kind == Kind::Name => &t.text,
            _ => "",
        }
    }
}

fn line_at(source: &str, at: usize) -> usize {
    source[..at].matches('\n').count() + 1
}

/// The tokens from `at` up to `end` (`%}` or `}}`), and where they end.
fn tokens(source: &str, mut at: usize, end: &str) -> (Vec<Token>, usize) {
    let mut out: Vec<Token> = Vec::new();
    let mut depth = 0usize;
    while let Some(c) = source[at..].chars().next() {
        let rest = &source[at..];
        if depth == 0 && rest.starts_with(end) {
            return (out, at + end.len());
        }
        let (kind, len) = if c.is_whitespace() {
            at += c.len_utf8();
            continue;
        } else if c == '"' || c == '\'' {
            let mut escaped = false;
            let close = rest[1..].char_indices().find(|(_, x)| {
                let found = *x == c && !escaped;
                escaped = *x == '\\' && !escaped;
                found
            });
            (Kind::Text, close.map_or(rest.len(), |(i, _)| i + 2))
        } else if c.is_alphanumeric() || c == '_' {
            (Kind::Name, rest.find(|x: char| !x.is_alphanumeric() && x != '_').unwrap_or(rest.len()))
        } else {
            match c {
                '{' | '(' | '[' => depth += 1,
                '}' | ')' | ']' => depth = depth.saturating_sub(1),
                _ => {}
            }
            let two = ["==", "!=", "<=", ">=", "//", "**"].iter().any(|s| rest.starts_with(s));
            (Kind::Sign, if two { 2 } else { c.len_utf8() })
        };
        let raw = &rest[..len];
        let text = if kind == Kind::Text { raw[1..].strip_suffix(c).unwrap_or(&raw[1..]) } else { raw };
        out.push(Token { kind, text: text.to_string(), line: line_at(source, at) });
        at += len;
    }
    (out, at)
}

fn tags(source: &str) -> Vec<Tag> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(open) = source[at..].find('{').map(|i| at + i) {
        let rest = &source[open..];
        if rest.starts_with("{#") {
            at = rest.find("#}").map_or(source.len(), |i| open + i + 2);
            continue;
        }
        let block = rest.starts_with("{%");
        if !block && !rest.starts_with("{{") {
            at = open + 1;
            continue;
        }
        let (mut tokens, end) = tokens(source, open + 2, if block { "%}" } else { "}}" });
        // The dashes of `{%-` and `-%}`.
        if tokens.first().is_some_and(|t| t.is("-") || t.is("+")) {
            tokens.remove(0);
        }
        if tokens.last().is_some_and(|t| t.is("-") || t.is("+")) {
            tokens.pop();
        }
        at = end;
        let tag = Tag { block, tokens };
        if tag.keyword() == "raw" {
            let close = source[at..].match_indices("endraw").map(|(i, _)| at + i).find(|i| source[..*i].trim_end_matches(['-', '+', ' ', '\n', '\r', '\t']).ends_with("{%"));
            at = close.map_or(source.len(), |i| source[i..].find("%}").map_or(source.len(), |n| i + n + 2));
            continue;
        }
        out.push(tag);
    }
    out
}

/// A view and what it refers to.
struct Source {
    file: String,
    tags: Vec<Tag>,
    macros: BTreeSet<String>,
    /// Macros, imported names and variables: everything that is not a helper.
    names: BTreeSet<String>,
    /// Views it extends, includes or imports.
    links: Vec<Link>,
}

struct Link {
    line: usize,
    /// Any one of them is enough: `{% include ["a", "b"] %}`.
    views: Vec<String>,
    optional: bool,
    /// `{% from "components.ui" import button %}`.
    macros: Vec<Token>,
}

fn read(file: String, text: &str) -> Source {
    // Rust scripts are not part of the view's own syntax.
    let tags = tags(&crate::rust_script::replace(text.to_string()));
    let mut out = Source { file, tags: Vec::new(), macros: BTreeSet::new(), names: BTreeSet::new(), links: Vec::new() };
    for tag in &tags {
        let t = &tag.tokens[..];
        let after = |word: &str| t.iter().position(|x| x.is(word)).map(|i| &t[i + 1..]);
        let names = |part: &[Token]| -> Vec<String> { part.iter().filter(|x| x.kind == Kind::Name).map(|x| x.text.clone()).collect() };
        match tag.keyword() {
            "macro" => {
                out.names.extend(names(t));
                out.macros.extend(t.get(1).map(|n| n.text.clone()));
            }
            "call" => {
                // The names in `{% call(user) list() %}`.
                if t.get(1).is_some_and(|x| x.is("(")) {
                    out.names.extend(names(&t[..t.iter().position(|x| x.is(")")).unwrap_or(t.len())]));
                }
            }
            "for" => out.names.extend(names(&t[..t.iter().position(|x| x.is("in")).unwrap_or(t.len())])),
            "set" | "with" => {
                for (i, x) in t.iter().enumerate() {
                    if x.kind == Kind::Name && t.get(i + 1).is_none_or(|n| n.is("=") || n.is(",") || n.is(")")) {
                        out.names.insert(x.text.clone());
                    }
                }
            }
            word @ ("extends" | "include" | "import" | "from") => {
                let line = t[0].line;
                let stop = ["ignore", "with", "without", "as", "import"];
                let target = &t[1..];
                let target = &target[..target.iter().position(|x| stop.iter().any(|s| x.is(s))).unwrap_or(target.len())];
                let views: Vec<String> = target.iter().filter(|x| x.kind == Kind::Text).map(|x| x.text.clone()).collect();
                // Names worked out while rendering cannot be checked.
                let fixed = target.iter().all(|x| x.kind == Kind::Text || x.is("[") || x.is("]") || x.is("(") || x.is(")") || x.is(","));
                let mut macros = Vec::new();
                if word == "import" {
                    out.names.extend(after("as").map(names).unwrap_or_default());
                }
                if word == "from" {
                    let mut original = true;
                    for x in after("import").unwrap_or_default() {
                        if x.is(",") {
                            original = true;
                        } else if x.kind == Kind::Name && !x.is("as") {
                            out.names.insert(x.text.clone());
                            if original {
                                macros.push(x.clone());
                            }
                            original = false;
                        }
                    }
                }
                if fixed && !views.is_empty() {
                    out.links.push(Link { line, views, optional: t.iter().any(|x| x.is("ignore")), macros });
                }
            }
            _ => {}
        }
    }
    out.tags = tags;
    out
}

// ---- looking for mistakes -----------------------------------------------------------

fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut corner = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let new = (corner + usize::from(x != *y)).min(row[j] + 1).min(row[j + 1] + 1);
            corner = row[j + 1];
            row[j + 1] = new;
        }
    }
    row[b.len()]
}

/// `. Did you mean `posts.index`?`, when a name is close.
fn did_you_mean<'a>(name: &str, known: impl IntoIterator<Item = &'a str>) -> String {
    let best = known.into_iter().map(|k| (distance(name, k), k)).min();
    match best {
        Some((far, k)) if far <= (name.chars().count() / 3).max(1) => format!(". Did you mean `{k}`?"),
        _ => String::new(),
    }
}

/// Whether the app has a filter (`0|name`) or a test (`0 is name`).
fn known(env: &Environment<'_>, sign: &str, name: &str) -> bool {
    // Too many values, so that a filter of the app never runs.
    let code = format!("0 {sign} {name}(1, 2, 3, 4, 5, 6, 7, 8, 9)");
    let result = env.compile_expression(&code).and_then(|e| e.eval(()));
    !matches!(result.map_err(|e| e.kind()), Err(ErrorKind::UnknownFilter | ErrorKind::UnknownTest))
}

/// Words that may stand before `(` without being a function.
const WORDS: [&str; 19] =
    ["and", "or", "not", "in", "is", "if", "elif", "else", "for", "call", "set", "with", "from", "import", "include", "extends", "do", "recursive", "filter"];
/// Functions the view language itself has.
const BUILT_IN: [&str; 4] = ["super", "caller", "loop", "self"];

struct Check<'a> {
    env: &'a Environment<'static>,
    views: &'a Views,
    urls: &'a UrlFor,
    sources: BTreeMap<String, Source>,
    helpers: BTreeSet<String>,
    problems: Vec<Problem>,
}

impl Check<'_> {
    fn problem(&mut self, file: &str, line: usize, message: String) {
        self.problems.push(Problem { file: file.to_string(), line, message });
    }

    fn no_view(&self, name: &str) -> String {
        format!("there is no view `{name}`{}", did_you_mean(name, self.sources.keys().map(String::as_str)))
    }

    /// The names a view can use: its own, and those of the views it is shown with.
    fn names_for(&self, view: &str) -> BTreeSet<String> {
        let mut group = BTreeSet::from([view.to_string()]);
        loop {
            let before = group.len();
            for (name, source) in &self.sources {
                let linked: Vec<&String> = source.links.iter().filter(|l| l.macros.is_empty()).flat_map(|l| &l.views).collect();
                if group.contains(name) || linked.iter().any(|v| group.contains(*v)) {
                    group.insert(name.clone());
                    group.extend(linked.into_iter().cloned());
                }
            }
            if group.len() == before {
                break;
            }
        }
        group.iter().filter_map(|v| self.sources.get(v)).flat_map(|s| s.names.iter().cloned()).collect()
    }

    fn links(&mut self, source: &Source) {
        for link in source.links.iter().filter(|l| !l.optional) {
            let found = link.views.iter().find_map(|v| self.sources.get(v).map(|s| (v, s)));
            let Some((name, target)) = found else {
                let message = self.no_view(&link.views[0]);
                self.problem(&source.file, link.line, message);
                continue;
            };
            let missing: Vec<(usize, String)> = link
                .macros
                .iter()
                .filter(|m| !target.names.contains(&m.text))
                .map(|m| (m.line, format!("`{name}` has no macro `{}`{}", m.text, did_you_mean(&m.text, target.macros.iter().map(String::as_str)))))
                .collect();
            for (line, message) in missing {
                self.problem(&source.file, line, message);
            }
        }
    }

    fn code(&mut self, source: &Source, names: &BTreeSet<String>) {
        for tag in &source.tags {
            let t = &tag.tokens;
            for (i, x) in t.iter().enumerate().filter(|(_, x)| x.kind == Kind::Name) {
                let before = i.checked_sub(1).map(|p| &t[p]);
                let is_test = before.is_some_and(|b| b.is("is")) || (i > 1 && t[i - 1].is("not") && t[i - 2].is("is"));
                let is_filter = before.is_some_and(|b| b.is("|")) || (i == 1 && tag.keyword() == "filter");
                if is_filter {
                    if !known(self.env, "|", &x.text) {
                        self.problem(&source.file, x.line, format!("there is no filter `{}`: add yours with `Views::default().filter(\"{0}\", ...)`", x.text));
                    }
                } else if is_test {
                    if !x.is("not") && !known(self.env, "is", &x.text) {
                        self.problem(&source.file, x.line, format!("`is {}` is not something a value can be tested for", x.text));
                    }
                } else if t.get(i + 1).is_some_and(|n| n.is("(")) && !before.is_some_and(|b| b.is(".")) {
                    let name = x.text.as_str();
                    if WORDS.contains(&name) || BUILT_IN.contains(&name) || names.contains(name) {
                        continue;
                    }
                    if !self.helpers.contains(name) {
                        let hint = did_you_mean(name, self.helpers.iter().chain(names).map(String::as_str));
                        self.problem(&source.file, x.line, format!("there is no function or macro `{name}`{hint}"));
                    } else if name == "route" {
                        self.route(source, &t[i..]);
                    } else if name == "react" {
                        self.react(source, &t[i..]);
                    }
                }
            }
        }
    }

    /// `react("Chart", sales=sales)`, starting at `react`.
    fn react(&mut self, source: &Source, t: &[Token]) {
        let Some(name) = t.get(2).filter(|n| n.kind == Kind::Text && t.get(3).is_some_and(|x| x.is(",") || x.is(")"))) else { return };
        if !crate::react::exists(self.views.dir(), &name.text) {
            let known = crate::react::names(self.views.dir());
            let hint = did_you_mean(&name.text, known.iter().map(String::as_str));
            self.problem(&source.file, name.line, format!("{}{hint}", crate::react::missing(&name.text)));
        }
    }

    /// `route("posts.show", id=post.id)`, starting at `route`.
    fn route(&mut self, source: &Source, t: &[Token]) {
        let Some(name) = t.get(2).filter(|n| n.kind == Kind::Text && t.get(3).is_some_and(|x| x.is(",") || x.is(")"))) else { return };
        let Some(path) = self.urls.path(&name.text) else {
            let hint = did_you_mean(&name.text, self.urls.names());
            self.problem(&source.file, name.line, format!("there is no route named `{}`{hint}", name.text));
            return;
        };
        let mut depth = 0;
        let mut given = Vec::new();
        for (i, x) in t.iter().enumerate().skip(1) {
            if x.is("(") || x.is("[") || x.is("{") {
                depth += 1;
            } else if x.is(")") || x.is("]") || x.is("}") {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            } else if depth == 1 && x.is("*") || x.is("**") {
                // `**params`: known only while rendering.
                return;
            } else if depth == 1 && x.is("=") {
                given.push(t[i - 1].text.as_str());
            }
        }
        let wanted = crate::route_rules::params(path).filter(|p| !p.optional).map(|p| p.name);
        let missing: Vec<String> = wanted.filter(|w| !given.contains(w)).map(|w| format!("{w}=...")).collect();
        if !missing.is_empty() {
            let message = format!("the route `{}` is `{path}`: write `route(\"{0}\", {})`", name.text, missing.join(", "));
            self.problem(&source.file, name.line, message);
        }
    }

    /// `view("name", ...)` and `.view("/path", "name")` in the app's Rust code.
    fn rust(&mut self, dir: &Path) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        let Ok(call) = Regex::new(r#"(?:\bview\(\s*|\.view\(\s*"[^"]*"\s*,\s*)"([^"/{}]*)"\s*[,)]"#) else { return };
        for path in entries.flatten().map(|e| e.path()) {
            if path.is_dir() {
                self.rust(&path);
                continue;
            }
            if !path.extension().is_some_and(|e| e == "rs") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            for found in call.captures_iter(&text) {
                let (Some(all), Some(name)) = (found.get(0), found.get(1)) else { continue };
                let start = text[..all.start()].rfind('\n').map_or(0, |i| i + 1);
                let commented = text[start..all.start()].trim_start().starts_with("//") || text[start..all.start()].contains(" //");
                if !commented && !self.sources.contains_key(name.as_str()) {
                    let mut message = self.no_view(name.as_str());
                    if !name.as_str().contains("::") {
                        message.push_str(&format!(" (`chy make:view {}` creates it)", name.as_str()));
                    }
                    self.problem(&slashes(&path), line_at(&text, name.start()), message);
                }
            }
        }
    }
}

fn slashes(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn collect(root: &Path, dir: &Path, out: &mut BTreeMap<String, Source>) {
    for path in std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()) {
        if path.is_dir() {
            collect(root, &path, out);
            continue;
        }
        let name = slashes(path.strip_prefix(root).unwrap_or(&path));
        let Some(name) = name.strip_suffix(".chy.rs").map(|n| n.replace('/', ".")) else { continue };
        if let Ok(text) = std::fs::read_to_string(&path) {
            out.insert(name, read(slashes(&path), &text));
        }
    }
}

/// Check the views, and the names of views in the Rust files below `src`.
pub(crate) fn check(views: &Views, urls: &UrlFor, src: &Path) -> Report {
    let mut sources = BTreeMap::new();
    collect(views.dir(), views.dir(), &mut sources);
    let names: Vec<String> = sources.keys().cloned().collect();
    // Views of plugins can be used, but are not for the app to correct.
    sources.extend(views.plugins().iter().map(|(name, text)| (name.clone(), read(name.clone(), text))));
    let env = views.env();
    let helpers = env.globals().map(|(name, _)| name.to_string()).collect();
    let mut check = Check { env, views, urls, sources, helpers, problems: Vec::new() };
    for name in &names {
        let can_use = check.names_for(name);
        let Some(source) = check.sources.remove(name) else { continue };
        match check.env.get_template(name) {
            Ok(_) => {
                // Put back a view that includes itself or is suggested.
                check.sources.insert(name.clone(), Source { file: source.file.clone(), tags: Vec::new(), macros: source.macros.clone(), names: source.names.clone(), links: Vec::new() });
                check.links(&source);
                check.code(&source, &can_use);
            }
            Err(e) => {
                let (_, line, message) = check.views.locate(&e);
                check.problem(&source.file, line.unwrap_or(1), message);
            }
        }
        check.sources.insert(name.clone(), source);
    }
    check.rust(src);
    let mut problems = check.problems;
    problems.sort();
    problems.dedup();
    Report { views: names.len(), problems }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::route::Route;

    fn run(name: &str, files: &[(&str, &str)]) -> Vec<String> {
        let dir = std::env::temp_dir().join(format!("chy-check-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (file, text) in files {
            let file = dir.join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        let routes = |route: &mut Route| {
            route.get("/", || async { "" }).name("home");
            route.get("/posts/{id}", || async { "" }).name("posts.show");
        };
        let views = Views::new(dir.join("views")).filter("money", |v: i64| v.to_string()).function("icon", |name: &str| name.to_string());
        let report = crate::App::new().routes(routes).views(views).check(&dir.join("src")).unwrap();
        let root = slashes(&dir);
        let out = report.problems.iter().map(|p| format!("{}:{}: {}", p.file.trim_start_matches(&root).trim_start_matches('/'), p.line, p.message)).collect();
        std::fs::remove_dir_all(&dir).unwrap();
        out
    }

    #[test]
    fn correct_views_have_no_problems() {
        let found = run(
            "correct",
            &[
                ("views/layouts/app.chy.rs", "{% set year = 2024 %}<title>{% block title %}{% endblock %}</title>{% block content %}{% endblock %}{% include \"nav\" %}"),
                ("views/nav.chy.rs", "<a href=\"{{ route('home') }}\">{{ icon(\"star\") }}</a>{% include \"extra\" ignore missing %}{% include [\"none\", \"card\"] %}"),
                ("views/card.chy.rs", "{% include kind %}{% raw %}{{ nothing() | nope }}{% endraw %}{# {{ nothing() }} #}{{ \"nothing() | nope\" }}"),
                ("views/ui.chy.rs", "{% macro button(label, look=\"a\") %}{{ label|upper }}{{ caller() }}{% endmacro %}{% macro box() %}{{ button(\"x\") }}{% endmacro %}"),
                (
                    "views/posts/show.chy.rs",
                    "{%- extends \"layouts.app\" -%}\n{% from \"ui\" import button as ok, box %}{% import \"ui\" as ui %}\n{% block content %}{{ super() }}{{ ok(\"a\") }}{{ ui.box() }}{{ price|money }}\n{% if post is defined and post is not none and (a or (b)) %}{% endif %}{{ route(\"posts.show\", id=post.id) }}{{ {\"a\": {\"b\": 1}} }}\n{% call(x) box() %}{{ x }}{% endcall %}{% for a in range(3) if (a) %}{% endfor %}{% endblock %}\n<script lang=\"rust\">let a = format!(\"{{{}}}\", nothing(1));</script>",
                ),
                ("src/web.rs", "fn a() { view(\"posts.show\", data! {}) }\n// view(\"gone\", ())\nroute.view(\"/about\", \"nav\");"),
            ],
        );
        assert_eq!(found, Vec::<String>::new());
    }

    #[test]
    fn views_of_plugins_are_known() {
        struct Reports;
        impl crate::Plugin for Reports {
            fn name(&self) -> &'static str {
                "reports"
            }
            fn views(&self) -> crate::plugin::PluginViews {
                &[("index", "{{ x|not_ours }}")]
            }
            fn setup(self, app: crate::App) -> crate::App {
                app
            }
        }
        let dir = std::env::temp_dir().join(format!("chy-check-plugin-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("views")).unwrap();
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("views/home.chy.rs"), "{% include \"reports::index\" %}").unwrap();
        std::fs::write(dir.join("src/a.rs"), "fn a() { view(\"reports::index\", ()); view(\"reports::indx\", ()) }").unwrap();
        let report = crate::App::bare().views(Views::new(dir.join("views"))).plugin(Reports).check(&dir.join("src")).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        let found: Vec<_> = report.problems.iter().map(|p| p.message.as_str()).collect();
        assert_eq!(found, ["there is no view `reports::indx`. Did you mean `reports::index`?"]);
    }

    #[test]
    fn says_what_is_wrong_and_where() {
        let found = run(
            "wrong",
            &[
                ("views/layouts/app.chy.rs", "{% block content %}{% endblock %}"),
                ("views/ui.chy.rs", "{% macro button(label) %}{% endmacro %}"),
                ("views/broken.chy.rs", "<p>\n{% if a %}\n</p>"),
                (
                    "views/list.chy.rs",
                    "{% extends \"layouts.ap\" %}\n{% from \"ui\" import buton %}\n{{ price|mony }}\n{{ rote(\"home\") }}\n{{ route(\"post.show\", id=1) }}\n{{ route(\"posts.show\") }}\n{% if a is tiny %}{% endif %}\n{% include \"nothing.here\" %}",
                ),
                ("src/web.rs", "fn a() {\n    view(\"lists\", data! {})\n}\nfn b(route: &mut Route) {\n    route.view(\"/about\", \"about\");\n}"),
            ],
        );
        let wanted = [
            "src/web.rs:2: there is no view `lists`. Did you mean `list`? (`chy make:view lists` creates it)",
            "src/web.rs:5: there is no view `about` (`chy make:view about` creates it)",
            "views/broken.chy.rs:2: ",
            "views/list.chy.rs:1: there is no view `layouts.ap`. Did you mean `layouts.app`?",
            "views/list.chy.rs:2: `ui` has no macro `buton`. Did you mean `button`?",
            "views/list.chy.rs:3: there is no filter `mony`",
            "views/list.chy.rs:4: there is no function or macro `rote`. Did you mean `route`?",
            "views/list.chy.rs:5: there is no route named `post.show`. Did you mean `posts.show`?",
            "views/list.chy.rs:6: the route `posts.show` is `/posts/{id}`: write `route(\"posts.show\", id=...)`",
            "views/list.chy.rs:7: `is tiny`",
            "views/list.chy.rs:8: there is no view `nothing.here`",
        ];
        assert_eq!(found.len(), wanted.len(), "{found:#?}");
        for (found, wanted) in found.iter().zip(wanted) {
            assert!(found.starts_with(wanted), "{found}\n  should start with\n{wanted}");
        }
    }
}
