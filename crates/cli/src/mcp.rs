//! `chy mcp`: an MCP server for AI agents, on stdin and stdout.
//!
//! It answers from the documentation on chyabrung.com and from what the other
//! `chy` commands say about the app in the current folder.

use crate::util::CliResult;
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::process::{Command, Stdio};

const DOCS: &str = "https://chyabrung.com/llms-full.txt";
const VERSIONS: [&str; 4] = ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"];
const HELP: &str = "Tools for apps made with Chyabrung, the fullstack web framework for Rust. \
Search the documentation before using a feature, and run check_views after changing views.";

/// The tools that are another `chy` command.
const COMMANDS: [(&str, &str, &[&str]); 4] = [
    ("inspect_app", "What the app in this folder is made of: settings, models, controllers, views, migrations.", &["inspect", "--json"]),
    ("list_routes", "Every route of the app with its method, path, name and middleware. Builds the app.", &["routes", "--json"]),
    ("list_schedule", "The scheduled tasks of the app and when each runs next. Builds the app.", &["schedule:list", "--json"]),
    ("check_views", "Mistakes in the views of the app, with file and line. Builds the app.", &["check", "--json"]),
];

/// `chy mcp`
pub fn run() -> CliResult {
    let mut docs = Docs::default();
    for line in std::io::stdin().lock().lines() {
        let line = line.map_err(|e| e.to_string())?;
        if line.trim().is_empty() {
            continue;
        }
        let answer = match serde_json::from_str::<Value>(&line) {
            Ok(message) => answer(&message, &mut docs),
            Err(e) => Some(json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": e.to_string() } })),
        };
        if let Some(answer) = answer {
            let mut out = std::io::stdout().lock();
            writeln!(out, "{answer}").and_then(|()| out.flush()).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// The answer to a message. Notifications have none.
fn answer(message: &Value, docs: &mut Docs) -> Option<Value> {
    let id = message.get("id")?;
    let params = &message["params"];
    let result = match message["method"].as_str()? {
        "initialize" => {
            let asked = params["protocolVersion"].as_str().filter(|v| VERSIONS.contains(v));
            json!({
                "protocolVersion": asked.unwrap_or("2025-06-18"),
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "chyabrung", "version": env!("CARGO_PKG_VERSION") },
                "instructions": HELP,
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({ "tools": tools() }),
        "tools/call" => {
            let (text, failed) = match call(&params["name"], &params["arguments"], docs) {
                Ok(text) => (text, false),
                Err(e) => (e, true),
            };
            json!({ "content": [{ "type": "text", "text": text }], "isError": failed })
        }
        other => {
            let error = json!({ "code": -32601, "message": format!("there is no method {other}") });
            return Some(json!({ "jsonrpc": "2.0", "id": id, "error": error }));
        }
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

fn tools() -> Vec<Value> {
    let text =
        |name: &str, about: &str| json!({ "type": "object", "properties": { name: { "type": "string", "description": about } }, "required": [name] });
    let mut tools = vec![
        json!({
            "name": "search_docs",
            "description": "Search the Chyabrung documentation. Gives the best matching parts of its pages.",
            "inputSchema": text("query", "Words to look for, such as `file upload validation`"),
            "annotations": { "readOnlyHint": true },
        }),
        json!({
            "name": "read_docs",
            "description": "Read a page of the Chyabrung documentation, or the list of pages with `index`.",
            "inputSchema": text("page", "The name of the page, such as `routing`, `views`, `live` or `index`"),
            "annotations": { "readOnlyHint": true },
        }),
    ];
    tools.extend(
        COMMANDS.iter().map(|(name, about, _)| json!({ "name": name, "description": about, "inputSchema": { "type": "object", "properties": {} } })),
    );
    tools
}

fn call(name: &Value, arguments: &Value, docs: &mut Docs) -> CliResult<String> {
    let argument = |key: &str| arguments[key].as_str().filter(|s| !s.trim().is_empty()).ok_or_else(|| format!("it needs `{key}`"));
    match name.as_str().unwrap_or_default() {
        "search_docs" => Ok(search(docs.pages()?, argument("query")?)),
        "read_docs" => read(docs.pages()?, argument("page")?),
        name => match COMMANDS.iter().find(|c| c.0 == name) {
            Some((_, _, args)) => chy(args),
            None => Err(format!("there is no tool {name}")),
        },
    }
}

/// Run another `chy` command, so that what it prints stays out of our answers.
fn chy(args: &[&str]) -> CliResult<String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let out = Command::new(exe).args(args).stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
    let printed = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if out.status.success() {
        return Ok(printed);
    }
    let problems = String::from_utf8_lossy(&out.stderr);
    Err(format!("{printed}\n{}", problems.trim()).trim().to_string())
}

#[derive(Default)]
struct Docs(Vec<Page>);

#[derive(Debug)]
struct Page {
    name: String,
    text: String,
}

impl Docs {
    /// The pages, downloaded the first time.
    fn pages(&mut self) -> CliResult<&[Page]> {
        if self.0.is_empty() {
            let url = std::env::var("CHY_DOCS_URL").unwrap_or_else(|_| DOCS.into());
            let failed = |e: String| format!("could not read the documentation at {url}: {e}");
            let response =
                crate::db::runtime()?.block_on(async { chyabrung_core::client::get(url.as_str()).await }).map_err(|e| failed(e.to_string()))?;
            self.0 = split(&response.text());
            if self.0.is_empty() {
                return Err(failed(format!("the answer was {}", response.status())));
            }
        }
        Ok(&self.0)
    }
}

/// The pages in `llms-full.txt`, each after `<!-- page: name -->`.
fn split(text: &str) -> Vec<Page> {
    let pages = text.split("<!-- page: ").skip(1);
    pages.filter_map(|p| p.split_once(" -->\n")).map(|(name, text)| Page { name: name.into(), text: text.trim().into() }).collect()
}

fn title(page: &Page) -> &str {
    page.text.lines().next().unwrap_or_default().trim_start_matches("# ")
}

fn read(pages: &[Page], name: &str) -> CliResult<String> {
    let name = name.trim().trim_end_matches('/').trim_end_matches(".md");
    let name = name.rsplit('/').next().unwrap_or(name);
    let index = || pages.iter().map(|p| format!("- {}: {}", p.name, title(p))).collect::<Vec<_>>().join("\n");
    if name == "index" {
        return Ok(index());
    }
    let page = pages.iter().find(|p| p.name.eq_ignore_ascii_case(name));
    page.map(|p| p.text.clone()).ok_or_else(|| format!("there is no page `{name}`. The pages are:\n{}", index()))
}

/// The parts of a page: from one `## heading` to the next, not inside code.
fn parts(page: &Page) -> Vec<String> {
    let (mut parts, mut code) = (vec![String::new()], false);
    for line in page.text.lines() {
        code ^= line.trim_start().starts_with("```");
        if !code && line.starts_with("## ") {
            parts.push(String::new());
        }
        if let Some(part) = parts.last_mut() {
            part.push_str(line);
            part.push('\n');
        }
    }
    parts
}

fn search(pages: &[Page], query: &str) -> String {
    let query = query.to_lowercase();
    let words: Vec<&str> = query.split(|c: char| !c.is_alphanumeric() && c != '_').filter(|w| w.len() > 1).collect();
    let mut found: Vec<(usize, &Page, String)> = Vec::new();
    for page in pages {
        let name = format!("{} {}", page.name, title(page)).to_lowercase();
        for part in parts(page) {
            let text = part.to_lowercase();
            let heading = text.lines().next().unwrap_or_default();
            let score = |w: &&str| match text.matches(*w).count() {
                0 => 0,
                n => 10 + n.min(5) + 8 * usize::from(heading.contains(*w)) + 4 * usize::from(name.contains(*w)),
            };
            let score: usize = words.iter().map(score).sum();
            if score > 0 {
                found.push((score, page, part));
            }
        }
    }
    found.sort_by_key(|f| std::cmp::Reverse(f.0));
    if found.is_empty() {
        return "Nothing found. Try other words, or read_docs with `index` for the list of pages.".into();
    }
    found.iter().take(5).map(|(_, page, part)| format!("[page: {}]\n{}", page.name, part.trim())).collect::<Vec<_>>().join("\n\n---\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn docs() -> Docs {
        Docs(split(
            "<!-- page: routing -->\n# Routing\n\nOne line per route.\n\n## Groups\n\n```sh\n## not a heading\n```\nA prefix for many routes.\n\n<!-- page: mail -->\n# Mail\n\nSend emails.\n",
        ))
    }

    fn ask(method: &str, params: Value) -> Value {
        answer(&json!({ "jsonrpc": "2.0", "id": 7, "method": method, "params": params }), &mut docs()).unwrap()
    }

    #[test]
    fn speaks_mcp() {
        let hello = ask("initialize", json!({ "protocolVersion": "2025-03-26" }));
        assert_eq!((&hello["id"], &hello["result"]["protocolVersion"]), (&json!(7), &json!("2025-03-26")));
        assert_eq!(ask("initialize", json!({ "protocolVersion": "1999" }))["result"]["protocolVersion"], "2025-06-18");
        assert!(answer(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }), &mut docs()).is_none());
        assert_eq!(ask("tools/list", json!({}))["result"]["tools"].as_array().unwrap().len(), 6);
        assert_eq!(ask("nope", json!({}))["error"]["code"], -32601);
    }

    #[test]
    fn finds_and_reads_pages() {
        let call = |name: &str, arguments: Value| {
            let result = ask("tools/call", json!({ "name": name, "arguments": arguments }))["result"].clone();
            (result["content"][0]["text"].as_str().unwrap().to_string(), result["isError"] == true)
        };
        let (found, _) = call("search_docs", json!({ "query": "route prefix" }));
        assert!(found.starts_with("[page: routing]\n## Groups") && found.contains("## not a heading"), "{found}");
        assert_eq!(call("read_docs", json!({ "page": "mail.md" })), ("# Mail\n\nSend emails.".into(), false));
        assert_eq!(call("read_docs", json!({ "page": "index" })).0, "- routing: Routing\n- mail: Mail");
        assert!(call("read_docs", json!({ "page": "nope" })).1 && call("read_docs", json!({})).1 && call("nope", json!({})).1);
    }
}
