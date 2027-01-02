//! The routes of an app, the middleware in front of them and what answers
//! them. The app says so itself, through `chy routes --json`.

use crate::svg::{escape, Card, Line, Picture, Row, Sign};
use crate::Result;
use serde_json::Value;
use std::process::{Command, Stdio};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Route {
    pub method: String,
    pub path: String,
    pub name: Option<String>,
    /// Outermost first.
    pub middleware: Vec<String>,
    /// `x-api-version: 1`, when a header selects this route.
    pub version: Option<String>,
    /// `PostController::index`, `web::home`, `view:about` or `live:TodoList`.
    pub handler: Option<String>,
}

/// What `chy routes --json` prints. `chy diagram` says which `chy` it is.
pub fn ask(features: Option<&str>) -> Result<String> {
    let chy = std::env::var_os("CHY_PROGRAM").unwrap_or_else(|| "chy".into());
    let mut command = Command::new(chy);
    command.args(["routes", "--json"]);
    if let Some(features) = features {
        command.args(["--features", features]);
    }
    println!("building the app to read its routes");
    let out = command.stderr(Stdio::inherit()).output().map_err(|e| format!("cannot start `chy routes`: {e}"))?;
    if !out.status.success() {
        return Err("`chy routes` could not read the routes, see above".into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The list starts on a line of its own, after what `chy` says.
pub fn read(text: &str) -> Result<Vec<Route>> {
    let mut at = 0;
    let start = text.split_inclusive('\n').find_map(|line| {
        let here = at;
        at += line.len();
        line.starts_with('[').then_some(here)
    });
    let list: Option<Vec<Value>> = start.and_then(|s| serde_json::from_str(&text[s..]).ok());
    let list = list.ok_or("`chy routes` gave an answer this version can't read: run `chy self-update`")?;
    let text = |v: &Value| v.as_str().map(str::to_owned);
    let route = |r: &Value| Route {
        method: text(&r["method"]).unwrap_or_default(),
        path: text(&r["path"]).unwrap_or_default(),
        name: text(&r["name"]),
        middleware: r["middleware"].as_array().into_iter().flatten().filter_map(text).collect(),
        version: text(&r["version_header"]),
        handler: text(&r["handler"]),
    };
    Ok(list.iter().map(route).collect())
}

/// How many middleware all routes start with.
fn shared(routes: &[Route]) -> usize {
    let Some((first, rest)) = routes.split_first().filter(|(_, rest)| !rest.is_empty()) else { return 0 };
    let same = |r: &Route| first.middleware.iter().zip(&r.middleware).take_while(|(a, b)| a == b).count();
    rest.iter().map(same).min().unwrap_or(0)
}

/// `/api/v1/posts/{id}` belongs to `/api/v1/posts`, below `/api/v1`.
fn group(path: &str) -> (String, String) {
    let mut below = String::new();
    for part in path.split('/').filter(|p| !p.is_empty()) {
        if part.starts_with('{') {
            break;
        }
        let version = part.strip_prefix('v').is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
        let whole = format!("{below}/{part}");
        if part != "api" && !version {
            return (whole, if below.is_empty() { "/".into() } else { below });
        }
        below = whole;
    }
    let below = if below.is_empty() { "/".to_string() } else { below };
    (below.clone(), below)
}

/// The routes by address. An address with one route goes with its neighbors:
/// `/about` and `/terms` are both below `/`.
fn groups(routes: &[Route]) -> Vec<(String, Vec<usize>)> {
    let places: Vec<(String, String)> = routes.iter().map(|r| group(&r.path)).collect();
    let mut out: Vec<(String, Vec<usize>)> = Vec::new();
    for (i, (own, below)) in places.iter().enumerate() {
        let alone = places.iter().filter(|(other, _)| other == own).count() == 1;
        let name = if alone { below } else { own };
        match out.iter_mut().find(|(n, _)| n == name) {
            Some((_, members)) => members.push(i),
            None => out.push((name.clone(), vec![i])),
        }
    }
    out
}

/// The card and the row of a handler.
fn place(handler: &str) -> (String, String) {
    if let Some(view) = handler.strip_prefix("view:") {
        return ("Views".into(), view.into());
    }
    if let Some(page) = handler.strip_prefix("live:") {
        return ("Live pages".into(), page.into());
    }
    let (owner, name) = handler.rsplit_once("::").unwrap_or(("", handler));
    (owner.into(), name.into())
}

fn tone(method: &str) -> &'static str {
    match method {
        "GET" | "HEAD" => "get",
        "POST" => "post",
        "PUT" | "PATCH" => "put",
        "DELETE" => "delete",
        _ => "",
    }
}

/// The path with the header that selects it.
fn address(r: &Route) -> String {
    // The name that files below a folder have inside the framework.
    let path = r.path.replace("{*chy_static_path}", "{*file}");
    r.version.as_ref().map_or(path.clone(), |v| format!("{path} ({v})"))
}

/// Routes on the left, what answers them on the right.
pub fn picture(routes: &[Route]) -> Picture {
    let shared = shared(routes);
    let mut picture = Picture::default();
    if shared > 0 {
        let rows = routes[0].middleware[..shared].iter().enumerate();
        let rows = rows.map(|(i, name)| Row { mark: (i + 1).to_string(), text: name.clone(), ..Row::default() }).collect();
        picture.first = Some(0);
        picture.cards.push(Card { title: "Every route".into(), note: "middleware, in order".into(), rows });
    }
    let mut answers: Vec<(usize, usize, String)> = Vec::new();
    for (name, members) in groups(routes) {
        let card = picture.cards.len();
        picture.cards.push(Card { title: name, ..Card::default() });
        for i in members {
            let r = &routes[i];
            let note = r.middleware[shared..].join(", ");
            answers.extend(r.handler.clone().map(|h| (card, picture.cards[card].rows.len(), h)));
            picture.cards[card].rows.push(Row { mark: r.method.clone(), tone: tone(&r.method), text: address(r), note });
        }
    }
    let before = picture.cards.len();
    for (card, row, handler) in answers {
        let (owner, name) = place(&handler);
        let at = picture.cards[before..].iter().position(|c| c.title == owner).map_or(picture.cards.len(), |p| p + before);
        if at == picture.cards.len() {
            picture.cards.push(Card { title: owner, ..Card::default() });
        }
        let rows = &mut picture.cards[at].rows;
        let to = rows.iter().position(|r| r.text == name).unwrap_or(rows.len());
        if to == rows.len() {
            rows.push(Row { text: name, ..Row::default() });
        }
        let from = &picture.cards[card].rows[row];
        let title = format!("{} {} → {handler}", from.mark, from.text);
        picture.lines.push(Line { from: (at, Some(to)), to: (card, Some(row)), signs: (Sign::Arrow, Sign::None), many: None, dashed: false, title });
    }
    picture
}

/// The routes as a table with filters, for the page.
pub fn list(routes: &[Route]) -> String {
    let shared = shared(routes);
    let mut methods: Vec<&str> = Vec::new();
    let mut middleware: Vec<&str> = Vec::new();
    for r in routes {
        if !methods.contains(&r.method.as_str()) {
            methods.push(&r.method);
        }
        for name in &r.middleware[shared..] {
            if !middleware.contains(&name.as_str()) {
                middleware.push(name);
            }
        }
    }
    middleware.sort_unstable();
    let mut out = String::from("<div class=\"filters\"><div role=\"group\" aria-label=\"Methods\">");
    for m in methods {
        out.push_str(&format!("<button data-method=\"{0}\" aria-pressed=\"false\" class=\"{1}\">{0}</button>", escape(m), tone(m)));
    }
    out.push_str("</div>");
    if !middleware.is_empty() {
        out.push_str("<select id=\"middleware\" aria-label=\"Middleware\"><option value=\"\">Any middleware</option>");
        for (sign, label) in [("+", "With"), ("-", "Without")] {
            out.push_str(&format!("<optgroup label=\"{label}\">"));
            out.extend(middleware.iter().map(|m| format!("<option value=\"{sign}{0}\">{1} {0}</option>", escape(m), label.to_lowercase())));
            out.push_str("</optgroup>");
        }
        out.push_str("</select>");
    }
    out.push_str("</div>");
    out.push_str("<table><thead><tr><th>Method</th><th>Path</th><th>Handler</th><th>Middleware</th><th>Name</th></tr></thead>");
    for (group, members) in groups(routes) {
        out.push_str(&format!("<tbody><tr class=\"group\"><th colspan=\"5\" scope=\"rowgroup\">{}</th></tr>", escape(&group)));
        for r in members.iter().map(|i| &routes[*i]) {
            let own = &r.middleware[shared..];
            out.push_str(&format!(
                "<tr class=\"route\" data-method=\"{method}\" data-middleware=\"{}\"><td class=\"{}\">{method}</td><td>{}</td><td>{}</td><td>{}</td><td class=\"soft\">{}</td></tr>",
                escape(&own.join("\n")),
                tone(&r.method),
                escape(&address(r)),
                escape(r.handler.as_deref().unwrap_or("-")),
                escape(&if own.is_empty() { "-".into() } else { own.join(", ") }),
                escape(r.name.as_deref().unwrap_or("-")),
                method = escape(&r.method),
            ));
        }
        out.push_str("</tbody>");
    }
    out.push_str("</table><p id=\"none\" hidden>No route fits. Clear the search or the filters.</p>");
    out
}

/// A diagram that GitHub, GitLab and many editors draw themselves.
pub fn mermaid(routes: &[Route]) -> String {
    let shared = shared(routes);
    let text = |s: &str| s.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;");
    let mut out = String::from("flowchart LR\n");
    if shared > 0 {
        out.push_str(&format!("    every[\"every route: {}\"]\n", text(&routes[0].middleware[..shared].join(", "))));
    }
    for (n, (name, members)) in groups(routes).iter().enumerate() {
        out.push_str(&format!("    subgraph g{n}[\"{}\"]\n", text(name)));
        for i in members {
            out.push_str(&format!("        r{i}[\"{} {}\"]\n", text(&routes[*i].method), text(&address(&routes[*i]))));
        }
        out.push_str("    end\n");
    }
    let mut handlers: Vec<&str> = Vec::new();
    for (i, r) in routes.iter().enumerate() {
        let Some(handler) = r.handler.as_deref() else { continue };
        let h = handlers.iter().position(|h| *h == handler).unwrap_or_else(|| {
            out.push_str(&format!("    h{}([\"{}\"])\n", handlers.len(), text(handler)));
            handlers.push(handler);
            handlers.len() - 1
        });
        let own = r.middleware[shared..].join(", ");
        let own = if own.is_empty() { String::new() } else { format!("|\"{}\"|", text(&own)) };
        out.push_str(&format!("    r{i} -->{own} h{h}\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANSWER: &str = r#"▐╳╳▌ building the app to read its routes
[
  {"method":"GET","path":"/","name":"home","middleware":["logger","csrf"],"version_header":null,"handler":"web::home"},
  {"method":"GET","path":"/about","middleware":["logger","csrf"],"handler":"view:about"},
  {"method":"GET","path":"/api/posts","middleware":["logger","csrf"],"handler":"PostController::index"},
  {"method":"PUT","path":"/api/posts/{id}","middleware":["logger","csrf","require_auth"],"handler":"PostController::update"},
  {"method":"PATCH","path":"/api/posts/{id}","middleware":["logger","csrf","require_auth"],"handler":"PostController::update"},
  {"method":"GET","path":"/api/health","middleware":["logger"]}
]
"#;

    #[test]
    fn connects_routes_with_their_handlers() {
        let routes = read(ANSWER).unwrap();
        let p = picture(&routes);
        let titles: Vec<&str> = p.cards.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(titles, ["Every route", "/", "/api/posts", "/api", "web", "Views", "PostController"]);
        assert_eq!((p.first, p.cards[0].rows.len()), (Some(0), 1), "only `logger` is on every route");
        let put = &p.cards[2].rows[1];
        assert_eq!((put.mark.as_str(), put.text.as_str(), put.note.as_str()), ("PUT", "/api/posts/{id}", "csrf, require_auth"));
        assert_eq!(p.cards[6].rows.len(), 2, "PUT and PATCH have one handler");
        assert_eq!(p.lines.len(), 5);
        assert_eq!(p.lines[1].title, "GET /about → view:about");
        let text = mermaid(&routes);
        assert!(text.contains("r3 -->|\"csrf, require_auth\"| h3") && text.contains("r0 -->|\"csrf\"| h0") && !text.contains("r5 --"), "{text}");
    }

    #[test]
    fn lists_routes_with_filters() {
        let list = list(&read(ANSWER).unwrap());
        assert_eq!((list.matches("class=\"route\"").count(), list.matches("class=\"group\"").count()), (6, 3));
        assert!(!list.contains("logger") && list.contains("<td>PostController::update</td><td>csrf, require_auth</td>"), "{list}");
        assert!(list.contains("value=\"-require_auth\"") && list.contains("data-middleware=\"csrf\nrequire_auth\"") && !list.contains("value=\"+logger\""));
        assert!(list.contains("<td class=\"soft\">home</td>"));
    }

    #[test]
    fn groups_addresses() {
        let of = |path: &str| group(path).0;
        assert_eq!([of("/"), of("/posts/{id}"), of("/api/v2/posts"), of("/{slug}"), of("/api")], ["/", "/posts", "/api/v2/posts", "/", "/api"]);
        assert!(read("nothing").is_err() && read("[]").unwrap().is_empty());
    }
}
