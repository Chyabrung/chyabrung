//! `chy-diagram`: pictures of an app. `chy add diagram` installs it, and
//! `chy diagram` starts it.

#![forbid(unsafe_code)]

mod er;
mod layout;
mod routes;
mod svg;

use clap::{Args, Parser, Subcommand};
use er::Er;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use svg::{count, Picture, Words};

/// Errors are sentences for the user.
type Result<T = ()> = std::result::Result<T, String>;

#[derive(Parser)]
#[command(name = "chy diagram", bin_name = "chy diagram", version, about = "Show your app as a diagram")]
struct Cli {
    #[command(subcommand)]
    kind: Kind,
}

#[derive(Subcommand)]
enum Kind {
    /// The tables with their columns, and how they belong together
    Er {
        #[command(flatten)]
        save: Save,
    },
    /// The routes with their middleware, and what answers them (builds the app)
    Routes {
        #[command(flatten)]
        save: Save,
        /// Extra cargo features
        #[arg(long)]
        features: Option<String>,
    },
}

#[derive(Args)]
struct Save {
    /// Save it: a .html, .svg or .mmd file, or a folder for an .svg and a .mmd
    #[arg(long)]
    out: Option<PathBuf>,
    /// Write the page without opening the browser
    #[arg(long)]
    no_open: bool,
}

fn main() -> ExitCode {
    let done = match Cli::parse().kind {
        Kind::Er { save } => er(&save),
        Kind::Routes { save, features } => routes(&save, features.as_deref()),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("\x1b[31merror:\x1b[0m {message}");
            ExitCode::FAILURE
        }
    }
}

fn er(save: &Save) -> Result {
    let app = app_name()?;
    let er = Er::read(Path::new("."));
    if er.tables.is_empty() {
        return Err("this app has no tables yet. Make the first: `chy make:model Post --fields \"title,body:text\" -m`".into());
    }
    for (from, to) in &er.missing {
        println!("\x1b[33m!\x1b[0m `{from}` points to `{to}`, which is not in this app: left out");
    }
    let about = format!("{}, {}", count(er.tables.len(), "table"), count(er.links.len(), "relation"));
    save.write(&er::picture(&er), &er::mermaid(&er), &Words { app: &app, kind: "er", about, thing: "table", list: String::new() })
}

fn routes(save: &Save, features: Option<&str>) -> Result {
    let app = app_name()?;
    let routes = routes::read(&routes::ask(features)?)?;
    if routes.is_empty() {
        return Err("this app has no routes yet. Add one in src/routes/web.rs: `route.get(\"/\", home);`".into());
    }
    if routes.iter().all(|r| r.handler.is_none()) {
        println!("\x1b[33m!\x1b[0m no route has a handler with a name, so none are shown. Run `chy upgrade` if this app uses chyabrung 0.4 or older");
    }
    let about = count(routes.len(), "route");
    save.write(&routes::picture(&routes), &routes::mermaid(&routes), &Words { app: &app, kind: "routes", about, thing: "route", list: routes::list(&routes) })
}

fn app_name() -> Result<String> {
    let text = std::fs::read_to_string("Cargo.toml").map_err(|_| "no Cargo.toml here: run `chy diagram` in the folder of your app")?;
    let table: toml::Table = text.parse().map_err(|e| format!("Cargo.toml: {e}"))?;
    Ok(table.get("package").and_then(|p| p.get("name")?.as_str()).unwrap_or("app").to_string())
}

fn write(path: &Path, text: &str) -> Result {
    let failed = |e: std::io::Error| format!("cannot write {}: {e}", path.display());
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).map_err(failed)?;
    }
    std::fs::write(path, text).map_err(failed)?;
    println!("\x1b[32m✓\x1b[0m saved {}", path.display().to_string().replace('\\', "/"));
    Ok(())
}

fn open(path: &Path) -> bool {
    let (program, before): (&str, &[&str]) = match std::env::consts::OS {
        "windows" => ("rundll32", &["url.dll,FileProtocolHandler"]),
        "macos" => ("open", &[]),
        _ => ("xdg-open", &[]),
    };
    let Ok(path) = std::path::absolute(path) else { return false };
    Command::new(program).args(before).arg(path).stdout(Stdio::null()).stderr(Stdio::null()).spawn().is_ok()
}

impl Save {
    fn write(&self, picture: &Picture, mermaid: &str, words: &Words) -> Result {
        let kind = words.kind;
        let Some(out) = self.out.as_deref() else {
            let path = PathBuf::from(format!("target/diagrams/{kind}.html"));
            write(&path, &svg::page(picture, words))?;
            if !self.no_open && !open(&path) {
                println!("  open it in your browser");
            }
            return Ok(());
        };
        match out.extension().and_then(|e| e.to_str()) {
            Some("html") => write(out, &svg::page(picture, words)),
            Some("svg") => write(out, &svg::svg(picture)),
            Some("mmd") => write(out, mermaid),
            None if !out.is_file() => {
                write(&out.join(format!("{kind}.svg")), &svg::svg(picture))?;
                write(&out.join(format!("{kind}.mmd")), mermaid)
            }
            _ => Err(format!("`{}` can't be a diagram: name a .html, .svg or .mmd file, or a folder", out.display())),
        }
    }
}
