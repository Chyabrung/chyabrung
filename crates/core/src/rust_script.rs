//! `<script lang="rust">` in views: finding the scripts and putting tags in
//! their place. `chy` compiles them to `dist/rust/`.

use regex::Regex;
use std::sync::OnceLock;

/// Where `chy` puts the compiled scripts of an app.
pub const OUT_DIR: &str = "dist/rust";
/// Where they are served.
pub(crate) const URL: &str = "/_chy/rust";

/// One `<script lang="rust">` of a view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Script {
    /// The name of its compiled function, made from the code.
    pub name: String,
    /// The Rust code.
    pub code: String,
    /// The line of the view the code starts on, from 1.
    pub line: usize,
    start: usize,
    end: usize,
}

fn name_of(code: &str) -> String {
    let hash = code.bytes().filter(|b| *b != b'\r').fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    format!("script_{hash:016x}")
}

/// The Rust scripts of a view.
pub fn find(source: &str) -> Vec<Script> {
    static TAG: OnceLock<Option<Regex>> = OnceLock::new();
    static LANG: OnceLock<Option<Regex>> = OnceLock::new();
    let tag = TAG.get_or_init(|| Regex::new(r"(?is)<script\b([^>]*)>(.*?)</script\s*>").ok());
    let lang = LANG.get_or_init(|| Regex::new(r#"(?i)\blang\s*=\s*["']?rust\b"#).ok());
    let (Some(tag), Some(lang)) = (tag, lang) else { return Vec::new() };
    tag.captures_iter(source)
        .filter_map(|c| {
            let (all, attrs, code) = (c.get(0)?, c.get(1)?, c.get(2)?);
            lang.is_match(attrs.as_str()).then(|| Script {
                name: name_of(code.as_str()),
                code: code.as_str().to_string(),
                line: source[..code.start()].matches('\n').count() + 1,
                start: all.start(),
                end: all.end(),
            })
        })
        .collect()
}

/// The view with a tag in place of each script. Line numbers stay the same.
pub(crate) fn replace(source: String) -> String {
    let scripts = find(&source);
    if scripts.is_empty() {
        return source;
    }
    let version = std::fs::metadata(format!("{OUT_DIR}/scripts_bg.wasm"))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis());
    let mut out = String::with_capacity(source.len());
    let mut at = 0;
    for s in scripts {
        out.push_str(&source[at..s.start]);
        out.push_str(&format!("<script type=\"text/x-rust\" data-rust=\"{}\" data-v=\"{version}\"></script>", s.name));
        out.push_str(&"\n".repeat(source[s.start..s.end].matches('\n').count()));
        at = s.end;
    }
    out.push_str(&source[at..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_and_replaces() {
        let view = "<p>\n<script>let js = 1</script>\n<script lang=\"rust\">\n  find(\"a\");\n</script>\n<b>{{ x }}</b><SCRIPT async lang=rust>log(1)</SCRIPT>";
        let found = find(view);
        assert_eq!(found.iter().map(|s| (s.line, s.code.trim())).collect::<Vec<_>>(), [(3, "find(\"a\");"), (6, "log(1)")]);
        assert_ne!(found[0].name, found[1].name);
        assert_eq!(find("<script lang=\"rust\">a\r\nb</script>")[0].name, find("<script lang='rust'>a\nb</script>")[0].name);
        let html = replace(view.into());
        assert_eq!(html.lines().count(), view.lines().count());
        assert!(html.contains("let js = 1") && !html.contains("find(") && html.contains(&found[0].name), "{html}");
        assert!(find("<script lang=\"rusty\">x</script>").is_empty());
    }
}
