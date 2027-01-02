//! Snapshots: compare a text with the one saved by an earlier run.

use crate::TestResponse;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde_json::Value;
use std::path::{Path, PathBuf};

const HIDDEN: &str = "[hidden]";

/// Compare `text` with `tests/snapshots/<name>.snap`.
///
/// The first run saves the file: look at it, and commit it. After a change
/// you meant to make, save the new text with `chy test --update-snapshots`.
/// Where the variable `CI` is set, a missing file fails the test.
#[track_caller]
pub fn assert_snapshot(name: &str, text: impl AsRef<str>) {
    let root = std::env::var_os("CARGO_MANIFEST_DIR")
        .map(PathBuf::from)
        .unwrap_or_default();
    let set =
        |name| std::env::var_os(name).is_some_and(|v| !v.is_empty() && v != "0" && v != "false");
    if let Err(why) = compare(
        &root.join("tests/snapshots"),
        name,
        text.as_ref(),
        set("CHY_UPDATE_SNAPSHOTS"),
        set("CI"),
    ) {
        panic!("{why}");
    }
}

fn compare(dir: &Path, name: &str, text: &str, update: bool, ci: bool) -> Result<(), String> {
    let safe = |c: char| c.is_alphanumeric() || "-_./".contains(c);
    if name.is_empty()
        || !name.chars().all(safe)
        || name
            .split('/')
            .any(|part| part.is_empty() || part.starts_with('.'))
    {
        return Err(format!(
            "`{name}` can't be the name of a snapshot: use letters, digits, `-` and `_`"
        ));
    }
    let file = dir.join(format!("{name}.snap"));
    let new = format!("{}\n", text.replace("\r\n", "\n").trim_end());
    let saved = std::fs::read_to_string(&file).map(|s| s.replace("\r\n", "\n"));
    match saved {
        Ok(old) if old == new => return Ok(()),
        Ok(old) if !update => {
            return Err(format!(
                "`{name}` is not what it was (- saved, + now):\n\n{}\nIf this is right, run `chy test --update-snapshots`.\nSaved in {}",
                difference(&old, &new),
                file.display()
            ))
        }
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("can't read {}: {e}", file.display())),
        Err(_) if ci && !update => {
            return Err(format!("there is no snapshot `{name}` yet: run the test on your computer, and commit {}", file.display()))
        }
        _ => {}
    }
    let saved = std::fs::create_dir_all(file.parent().unwrap_or(dir))
        .and_then(|()| std::fs::write(&file, new));
    saved.map_err(|e| format!("can't write {}: {e}", file.display()))
}

/// The lines from the first to the last change, with some around them.
fn difference(old: &str, new: &str) -> String {
    const AROUND: usize = 3;
    let (old, new): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let start = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let most = old.len().min(new.len()) - start;
    let end = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take(most)
        .take_while(|(a, b)| a == b)
        .count();
    let mut out = String::new();
    let mut add =
        |sign: &str, lines: &[&str]| lines.iter().for_each(|l| out += &format!("{sign} {l}\n"));
    add(" ", &old[start.saturating_sub(AROUND)..start]);
    add("-", &old[start..old.len() - end]);
    add("+", &new[start..new.len() - end]);
    add(
        " ",
        &old[old.len() - end..(old.len() - end + AROUND).min(old.len())],
    );
    out
}

fn hide(value: &mut Value, fields: &[String]) {
    match value {
        Value::Object(map) => {
            for (key, value) in map {
                if fields.contains(key) {
                    *value = HIDDEN.into();
                } else {
                    hide(value, fields);
                }
            }
        }
        Value::Array(list) => list.iter_mut().for_each(|v| hide(v, fields)),
        _ => {}
    }
}

/// Hide what stands between `before` and the next `"`.
fn hide_attribute(html: &str, before: &str) -> String {
    let mut parts = html.split(before);
    let mut out = parts.next().unwrap_or_default().to_string();
    for part in parts {
        let rest = part.find('"').map_or("", |i| &part[i..]);
        out += &format!("{before}{HIDDEN}{rest}");
    }
    out
}

impl TestResponse {
    /// Leave a JSON field out of the snapshot, wherever it is in the answer,
    /// because it is different every time: `.hide("created_at")`.
    pub fn hide(mut self, field: &str) -> Self {
        self.hidden.push(field.to_string());
        self
    }

    /// Compare the status and the body with those saved by an earlier run:
    /// see [`assert_snapshot`]. The CSRF token and the state of a live page
    /// are left out.
    #[track_caller]
    pub fn assert_snapshot(self, name: &str) -> Self {
        let body = match serde_json::from_slice::<Value>(&self.body) {
            Ok(mut json) => {
                hide(&mut json, &self.hidden);
                serde_json::to_string_pretty(&json).unwrap_or_default()
            }
            Err(_) => {
                assert!(
                    self.hidden.is_empty(),
                    "`.hide(..)` is for JSON, but the answer is:\n{}",
                    self.text()
                );
                let mut text = hide_attribute(&self.text(), "data-state=\"");
                if let Some(token) = self.csrf.as_deref().filter(|t| !t.is_empty()) {
                    text = hide_token(&text, token).replace(token, HIDDEN);
                }
                text
            }
        };
        assert_snapshot(name, format!("{}\n\n{body}", self.status));
        self
    }
}

/// Leave out the CSRF token as pages show it: a mask, and the token under it.
fn hide_token(text: &str, token: &str) -> String {
    let in_token = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    let is_token = |word: &str| {
        let Ok(both) = URL_SAFE_NO_PAD.decode(word) else { return false };
        let (mask, hidden) = both.split_at(both.len() / 2);
        URL_SAFE_NO_PAD.encode(mask.iter().zip(hidden).map(|(a, b)| a ^ b).collect::<Vec<u8>>()) == token
    };
    let words = text.split(|c| !in_token(c)).filter(|word| word.len() == 86);
    words.filter(|word| is_token(word)).fold(text.to_owned(), |text, word| text.replace(word, HIDDEN))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaves_out_the_csrf_token() {
        let (token, mask) = ([7u8; 32], [9u8; 32]);
        let both: Vec<u8> = mask.iter().copied().chain(token.iter().zip(mask).map(|(a, b)| a ^ b)).collect();
        let page = format!("<input value=\"{}\"> {}", URL_SAFE_NO_PAD.encode(both), "x".repeat(86));
        let hidden = hide_token(&page, &URL_SAFE_NO_PAD.encode(token));
        assert_eq!(hidden, format!("<input value=\"{HIDDEN}\"> {}", "x".repeat(86)));
    }

    #[test]
    fn saves_compares_and_updates() {
        let dir = std::env::temp_dir().join(format!("chy-snapshots-{}", std::process::id()));
        let check = |text, update, ci| compare(&dir, "pages/home", text, update, ci);
        assert!(check("a\nb", false, true)
            .unwrap_err()
            .contains("no snapshot `pages/home` yet"));
        check("a\nb", false, false).unwrap();
        check("a\r\nb\n", false, true).unwrap();
        let why = check("a\nc", false, false).unwrap_err();
        assert!(why.contains("  a\n- b\n+ c\n"), "{why}");
        check("a\nc", true, false).unwrap();
        check("a\nc", false, true).unwrap();
        assert!(compare(&dir, "../x", "", false, false).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn shows_only_what_changed() {
        assert_eq!(
            difference("1\n2\n3\n4\n5\n6\n", "1\n2\n3\n4\nx\n6\n"),
            "  2\n  3\n  4\n- 5\n+ x\n  6\n"
        );
        assert_eq!(difference("a\na\n", "a\n"), "  a\n- a\n");
        assert_eq!(difference("", "a\n"), "+ a\n");
    }

    #[test]
    fn hides_what_changes() {
        let mut v = serde_json::json!({ "data": [{ "id": 1, "at": 5 }], "at": { "x": 1 } });
        hide(&mut v, &["at".into()]);
        assert_eq!(
            v,
            serde_json::json!({ "data": [{ "id": 1, "at": HIDDEN }], "at": HIDDEN })
        );
        assert_eq!(
            hide_attribute("<a s=\"1\"><b s=\"2\">", "s=\""),
            "<a s=\"[hidden]\"><b s=\"[hidden]\">"
        );
    }
}
