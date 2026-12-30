//! A small, dependency-free syntax highlighter for documentation code blocks.

/// Escape text for HTML.
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
    out
}

struct Lang {
    keywords: &'static [&'static str],
    line_comment: &'static [&'static str],
    block_comment: bool,
    single_quote_strings: bool,
    rust: bool,
}

const RUST_KW: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern",
    "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub",
    "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true", "type",
    "unsafe", "use", "where", "while", "Some", "None", "Ok", "Err",
];
const SH_KW: &[&str] = &[
    "cargo", "chy", "cd", "export", "git", "curl", "set", "if", "then", "fi", "for", "do", "done",
    "echo", "sudo", "rustup", "npm", "npx", "docker",
];
const SQL_KW: &[&str] = &[
    "SELECT",
    "FROM",
    "WHERE",
    "INSERT",
    "INTO",
    "VALUES",
    "UPDATE",
    "SET",
    "DELETE",
    "CREATE",
    "TABLE",
    "DROP",
    "INDEX",
    "PRIMARY",
    "KEY",
    "NOT",
    "NULL",
    "AND",
    "OR",
    "ON",
    "JOIN",
    "LEFT",
    "INNER",
    "ORDER",
    "BY",
    "GROUP",
    "LIMIT",
    "AS",
    "UNIQUE",
    "REFERENCES",
    "DEFAULT",
    "INTEGER",
    "TEXT",
    "VARCHAR",
    "BIGINT",
    "BOOLEAN",
    "IF",
    "EXISTS",
    "AUTOINCREMENT",
    "select",
    "from",
    "where",
    "insert",
    "into",
    "values",
    "update",
    "set",
    "delete",
    "create",
    "table",
    "and",
    "or",
];
const JS_KW: &[&str] = &[
    "async",
    "await",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "declare",
    "default",
    "else",
    "export",
    "extends",
    "false",
    "finally",
    "for",
    "from",
    "function",
    "if",
    "import",
    "in",
    "let",
    "module",
    "new",
    "null",
    "of",
    "return",
    "switch",
    "this",
    "throw",
    "true",
    "try",
    "typeof",
    "undefined",
    "while",
];
const TOML_KW: &[&str] = &["true", "false"];
const JSON_KW: &[&str] = &["true", "false", "null"];
const DOCKER_KW: &[&str] = &[
    "FROM",
    "WORKDIR",
    "COPY",
    "RUN",
    "ENV",
    "EXPOSE",
    "CMD",
    "AS",
    "ARG",
    "ENTRYPOINT",
];
const CSS_KW: &[&str] = &["@import", "@source", "@apply", "@layer"];

fn lang(name: &str) -> Lang {
    match name.trim().to_ascii_lowercase().as_str() {
        "rust" | "rs" => Lang {
            keywords: RUST_KW,
            line_comment: &["//"],
            block_comment: true,
            single_quote_strings: false,
            rust: true,
        },
        "sh" | "bash" | "shell" | "console" | "powershell" | "ps1" => Lang {
            keywords: SH_KW,
            line_comment: &["#"],
            block_comment: false,
            single_quote_strings: true,
            rust: false,
        },
        "sql" => Lang {
            keywords: SQL_KW,
            line_comment: &["--"],
            block_comment: true,
            single_quote_strings: true,
            rust: false,
        },
        "toml" | "ini" | "dotenv" | "env" | "yaml" | "yml" => Lang {
            keywords: TOML_KW,
            line_comment: &["#"],
            block_comment: false,
            single_quote_strings: true,
            rust: false,
        },
        "js" | "jsx" | "ts" | "tsx" => Lang {
            keywords: JS_KW,
            line_comment: &["//"],
            block_comment: true,
            single_quote_strings: true,
            rust: false,
        },
        "json" => Lang {
            keywords: JSON_KW,
            line_comment: &[],
            block_comment: false,
            single_quote_strings: false,
            rust: false,
        },
        "dockerfile" | "docker" => Lang {
            keywords: DOCKER_KW,
            line_comment: &["#"],
            block_comment: false,
            single_quote_strings: true,
            rust: false,
        },
        "css" => Lang {
            keywords: CSS_KW,
            line_comment: &[],
            block_comment: true,
            single_quote_strings: true,
            rust: false,
        },
        _ => Lang {
            keywords: &[],
            line_comment: &[],
            block_comment: false,
            single_quote_strings: false,
            rust: false,
        },
    }
}

/// Split code into `(class, text)` tokens.
fn tokenize(code: &str, l: &Lang) -> Vec<(Option<&'static str>, String)> {
    let chars: Vec<char> = code.chars().collect();
    let mut out: Vec<(Option<&'static str>, String)> = Vec::new();
    let mut plain = String::new();
    let mut i = 0;
    let flush = |plain: &mut String, out: &mut Vec<(Option<&'static str>, String)>| {
        if !plain.is_empty() {
            out.push((None, std::mem::take(plain)));
        }
    };
    let starts = |i: usize, pat: &str| -> bool {
        pat.chars()
            .enumerate()
            .all(|(k, c)| chars.get(i + k) == Some(&c))
    };
    while i < chars.len() {
        let c = chars[i];
        // Line comments (but not Rust attributes / shebang-like `#[`).
        if let Some(pat) = l.line_comment.iter().find(|p| starts(i, p)) {
            let shell_hash_mid_word = *pat == "#" && i > 0 && !chars[i - 1].is_whitespace();
            if !shell_hash_mid_word && !(l.rust && starts(i, "#[")) {
                flush(&mut plain, &mut out);
                let start = i;
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
                out.push((Some("c"), chars[start..i].iter().collect()));
                continue;
            }
        }
        if l.block_comment && starts(i, "/*") {
            flush(&mut plain, &mut out);
            let start = i;
            i += 2;
            while i < chars.len() && !starts(i, "*/") {
                i += 1;
            }
            i = (i + 2).min(chars.len());
            out.push((Some("c"), chars[start..i].iter().collect()));
            continue;
        }
        // Rust attributes: #[derive(...)]
        if l.rust && starts(i, "#[") {
            flush(&mut plain, &mut out);
            let start = i;
            let mut depth = 0;
            while i < chars.len() {
                match chars[i] {
                    '[' => depth += 1,
                    ']' => {
                        depth -= 1;
                        if depth == 0 {
                            i += 1;
                            break;
                        }
                    }
                    '\n' => break,
                    _ => {}
                }
                i += 1;
            }
            out.push((Some("m"), chars[start..i].iter().collect()));
            continue;
        }
        // Strings.
        let rust_raw = l.rust
            && c == 'r'
            && (chars.get(i + 1) == Some(&'"')
                || (chars.get(i + 1) == Some(&'#') && chars.get(i + 2) == Some(&'"')));
        if c == '"' || (c == '\'' && l.single_quote_strings) || rust_raw {
            flush(&mut plain, &mut out);
            let start = i;
            if rust_raw {
                let hashes = if chars[i + 1] == '#' { 1 } else { 0 };
                i += 2 + hashes;
                while i < chars.len() {
                    if chars[i] == '"' && (hashes == 0 || chars.get(i + 1) == Some(&'#')) {
                        i += 1 + hashes;
                        break;
                    }
                    i += 1;
                }
            } else {
                let quote = c;
                i += 1;
                while i < chars.len() && chars[i] != quote {
                    if chars[i] == '\\' {
                        i += 1;
                    }
                    if chars.get(i) == Some(&'\n') && quote == '\'' {
                        break;
                    }
                    i += 1;
                }
                i = (i + 1).min(chars.len());
            }
            out.push((Some("s"), chars[start..i].iter().collect()));
            continue;
        }
        // Numbers.
        if c.is_ascii_digit()
            && (i == 0 || !(chars[i - 1].is_alphanumeric() || chars[i - 1] == '_'))
        {
            flush(&mut plain, &mut out);
            let start = i;
            while i < chars.len()
                && (chars[i].is_ascii_alphanumeric() || chars[i] == '_' || chars[i] == '.')
            {
                if chars[i] == '.' && !chars.get(i + 1).is_some_and(|d| d.is_ascii_digit()) {
                    break;
                }
                i += 1;
            }
            out.push((Some("n"), chars[start..i].iter().collect()));
            continue;
        }
        // Identifiers and keywords.
        if c.is_alphabetic()
            || c == '_'
            || (c == '@' && chars.get(i + 1).is_some_and(|n| n.is_alphabetic()))
        {
            let start = i;
            i += 1;
            while i < chars.len()
                && (chars[i].is_alphanumeric()
                    || chars[i] == '_'
                    || (chars[i] == '-' && !l.rust && l.keywords == SH_KW))
            {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            let class = if l.rust && chars.get(i) == Some(&'!') {
                i += 1;
                Some("m")
            } else if l.keywords.contains(&word.as_str()) {
                Some("k")
            } else if l.rust && word.chars().next().is_some_and(char::is_uppercase) {
                Some("t")
            } else if l.rust && chars.get(i) == Some(&'(') {
                Some("f")
            } else {
                None
            };
            match class {
                Some(cl) => {
                    flush(&mut plain, &mut out);
                    let text = if cl == "m" && l.rust && !word.starts_with('#') {
                        format!("{word}!")
                    } else {
                        word
                    };
                    out.push((Some(cl), text));
                }
                None => plain.push_str(&word),
            }
            continue;
        }
        plain.push(c);
        i += 1;
    }
    flush(&mut plain, &mut out);
    out
}

/// Highlight `code` into HTML lines (`<span class="line">…</span>`), keeping
/// token spans balanced across line breaks.
pub fn highlight_lines(code: &str, language: &str) -> Vec<String> {
    let code = code.strip_suffix('\n').unwrap_or(code);
    let tokens = tokenize(code, &lang(language));
    let mut lines = vec![String::new()];
    for (class, text) in tokens {
        for (n, part) in text.split('\n').enumerate() {
            if n > 0 {
                lines.push(String::new());
            }
            if part.is_empty() {
                continue;
            }
            if let Some(cur) = lines.last_mut() {
                match class {
                    Some(c) => {
                        cur.push_str(&format!("<span class=\"{c}\">{}</span>", escape(part)))
                    }
                    None => cur.push_str(&escape(part)),
                }
            }
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_tokens() {
        let html = highlight_lines(
            "#[derive(Debug)]\nlet x = vec![1, 2]; // hi\nlet s = \"a<b\";",
            "rust",
        )
        .join("\n");
        assert!(html.contains("<span class=\"m\">#[derive(Debug)]</span>"));
        assert!(html.contains("<span class=\"k\">let</span>"));
        assert!(html.contains("<span class=\"m\">vec!</span>"));
        assert!(html.contains("<span class=\"c\">// hi</span>"));
        assert!(html.contains("<span class=\"s\">&quot;a&lt;b&quot;</span>"));
    }

    #[test]
    fn multiline_spans_stay_balanced() {
        let lines = highlight_lines("/* one\ntwo */ x", "rust");
        assert_eq!(lines.len(), 2);
        assert!(lines[0].ends_with("</span>") && lines[1].starts_with("<span class=\"c\">"));
    }

    #[test]
    fn javascript() {
        let js = highlight_lines("// a\nimport { x } from \"https://b.c\";", "jsx").join("");
        assert!(js.contains("<span class=\"c\">// a</span>"), "{js}");
        assert!(js.contains("<span class=\"k\">import</span>"), "{js}");
        assert!(
            js.contains("<span class=\"s\">&quot;https://b.c&quot;</span>"),
            "{js}"
        );
    }

    #[test]
    fn shell_and_toml() {
        let sh = highlight_lines("chy new blog # create", "sh").join("");
        assert!(
            sh.contains("<span class=\"k\">chy</span>")
                && sh.contains("<span class=\"c\"># create</span>")
        );
        let toml = highlight_lines("port = 3000 # dev", "toml").join("");
        assert!(toml.contains("<span class=\"n\">3000</span>"));
    }
}
