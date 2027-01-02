//! SQL dialect differences between PostgreSQL, MySQL and SQLite.

use crate::value::Value;

/// A supported SQL dialect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    /// PostgreSQL
    Postgres,
    /// MySQL / MariaDB
    MySql,
    /// SQLite
    Sqlite,
}

impl Dialect {
    /// Detect the dialect from a connection URL.
    pub fn from_url(url: &str) -> Option<Dialect> {
        let scheme = url.split(':').next().unwrap_or("").to_ascii_lowercase();
        match scheme.as_str() {
            "postgres" | "postgresql" => Some(Dialect::Postgres),
            "mysql" | "mariadb" => Some(Dialect::MySql),
            "sqlite" => Some(Dialect::Sqlite),
            _ => None,
        }
    }

    /// The bind placeholder for the `n`th (1-based) parameter.
    pub fn placeholder(&self, n: usize) -> String {
        match self {
            Dialect::Postgres => format!("${n}"),
            _ => "?".to_string(),
        }
    }

    /// Quote an identifier, handling `table.column` and `*`.
    pub fn quote_ident(&self, ident: &str) -> String {
        let q = match self {
            Dialect::MySql => '`',
            _ => '"',
        };
        let ident = ident.trim();
        if let Some((col, alias)) = split_alias(ident) {
            return format!("{} AS {}", self.quote_ident(col), self.quote_ident(alias));
        }
        ident
            .split('.')
            .map(|part| {
                if part == "*" {
                    "*".to_string()
                } else {
                    let escaped = part.replace(q, &format!("{q}{q}"));
                    format!("{q}{escaped}{q}")
                }
            })
            .collect::<Vec<_>>()
            .join(".")
    }

    /// How many values one statement can bind.
    pub(crate) fn max_binds(&self) -> usize {
        match self {
            Dialect::Sqlite => 32_766,
            _ => 65_535,
        }
    }

    /// Render a value as an SQL literal (for DDL defaults, and lists too long to bind).
    pub fn literal(&self, v: &Value) -> String {
        match v {
            Value::Null => "NULL".into(),
            Value::Bool(b) => match self {
                Dialect::Sqlite => (if *b { "1" } else { "0" }).into(),
                _ => (if *b { "TRUE" } else { "FALSE" }).into(),
            },
            Value::Int(i) => i.to_string(),
            Value::Float(f) => f.to_string(),
            Value::Text(s) => match self {
                // MySQL also treats backslash as an escape character by default.
                Dialect::MySql => format!("'{}'", s.replace('\\', "\\\\").replace('\'', "''")),
                _ => format!("'{}'", s.replace('\'', "''")),
            },
            Value::Json(j) => self.literal(&Value::Text(j.to_string())),
            Value::Bytes(b) => {
                let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
                match self {
                    Dialect::Postgres => format!("'\\x{hex}'"),
                    _ => format!("X'{hex}'"),
                }
            }
        }
    }

    /// Convert `?` placeholders (outside of quotes) into this dialect's style.
    /// `??` becomes a real `?`, e.g. for PostgreSQL's JSONB operator.
    pub fn convert_placeholders(&self, sql: &str) -> String {
        if *self != Dialect::Postgres {
            return sql.to_string();
        }
        let mut out = String::with_capacity(sql.len() + 8);
        let mut n = 0;
        let mut quote: Option<char> = None;
        let mut chars = sql.chars().peekable();
        while let Some(c) = chars.next() {
            match (quote, c) {
                (None, '\'' | '"' | '`') => {
                    quote = Some(c);
                    out.push(c);
                }
                (Some(q), c) if c == q => {
                    quote = None;
                    out.push(c);
                }
                (None, '?') if chars.peek() == Some(&'?') => {
                    chars.next();
                    out.push('?');
                }
                (None, '?') => {
                    n += 1;
                    out.push_str(&format!("${n}"));
                }
                _ => out.push(c),
            }
        }
        out
    }
}

fn split_alias(ident: &str) -> Option<(&str, &str)> {
    let lower = ident.to_ascii_lowercase();
    lower.find(" as ").map(|i| (ident[..i].trim(), ident[i + 4..].trim()))
}

/// Validate a comparison operator.
pub fn valid_operator(op: &str) -> Option<&'static str> {
    Some(match op.trim().to_ascii_uppercase().as_str() {
        "=" => "=",
        "!=" | "<>" => "<>",
        "<" => "<",
        ">" => ">",
        "<=" => "<=",
        ">=" => ">=",
        "LIKE" => "LIKE",
        "NOT LIKE" => "NOT LIKE",
        "ILIKE" => "ILIKE",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting() {
        assert_eq!(Dialect::Postgres.quote_ident("users.id"), "\"users\".\"id\"");
        assert_eq!(Dialect::MySql.quote_ident("name"), "`name`");
        assert_eq!(Dialect::Sqlite.quote_ident("a\"b"), "\"a\"\"b\"");
        assert_eq!(Dialect::Sqlite.quote_ident("users.*"), "\"users\".*");
        assert_eq!(Dialect::Sqlite.quote_ident("name as n"), "\"name\" AS \"n\"");
    }

    #[test]
    fn text_literals_are_escaped() {
        let v = Value::Text(r"it's \' x".into());
        assert_eq!(Dialect::Postgres.literal(&v), r"'it''s \'' x'");
        assert_eq!(Dialect::MySql.literal(&v), r"'it''s \\'' x'");
    }

    #[test]
    fn placeholders() {
        assert_eq!(
            Dialect::Postgres.convert_placeholders("a = ? AND b = '?' AND c = ?"),
            "a = $1 AND b = '?' AND c = $2"
        );
        assert_eq!(Dialect::MySql.convert_placeholders("a = ?"), "a = ?");
        assert_eq!(Dialect::Postgres.convert_placeholders("tags ?? ? AND b = '??'"), "tags ? $1 AND b = '??'");
    }

    #[test]
    fn detects() {
        assert_eq!(Dialect::from_url("postgres://x"), Some(Dialect::Postgres));
        assert_eq!(Dialect::from_url("sqlite::memory:"), Some(Dialect::Sqlite));
        assert_eq!(Dialect::from_url("mysql://x"), Some(Dialect::MySql));
        assert_eq!(Dialect::from_url("redis://x"), None);
    }
}
