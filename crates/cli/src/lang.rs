//! `chy make:lang ne`: a language file with the texts to translate.

use crate::util::{write_new, CliResult};
use chyabrung_core::lang::ENGLISH;
use std::path::Path;

/// Create `lang/<code>.toml`: a copy of the app's English texts, with the
/// framework's own messages.
pub fn run(code: &str) -> CliResult {
    let mut parts = code.split('-');
    let language = parts.next().unwrap_or_default();
    let valid = matches!(language.len(), 2 | 3)
        && language.chars().all(|c| c.is_ascii_lowercase())
        && parts.all(|p| (2..=8).contains(&p.len()) && p.chars().all(|c| c.is_ascii_alphanumeric()));
    if !valid {
        return Err(format!("`{code}` is not a language code: use one like `ne`, `en` or `pt-BR`"));
    }
    crate::util::in_app()?;
    let app = std::fs::read_to_string("lang/en.toml").unwrap_or_default().replace("\r\n", "\n");
    write_new(Path::new(&format!("lang/{code}.toml")), &content(&app))?;
    println!("\n  translate the texts in lang/{code}.toml, and show them with {{{{ t(\"welcome\") }}}} in a view or t!(\"welcome\") in Rust");
    if code != "en" {
        println!("  visitors get the language of their browser; APP_LOCALE={code} in .env makes this one the default");
    }
    Ok(())
}

fn content(app: &str) -> String {
    if app.contains("[validation]") {
        return app.to_string();
    }
    let app = if app.trim().is_empty() { "welcome = \"Welcome, {name}!\"" } else { app.trim_end() };
    format!("{app}\n\n{ENGLISH}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_files_have_every_message() {
        for app in ["", "hi = \"Hi\"\n\n[cart]\nempty = \"Empty\"\n"] {
            let table: toml::Table = content(app).parse().unwrap();
            assert!(table["validation"]["min"]["characters"].is_str());
        }
        assert_eq!(content("[validation]\nrequired = \"x\""), "[validation]\nrequired = \"x\"");
    }
}
