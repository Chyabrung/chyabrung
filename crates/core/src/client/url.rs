//! URLs: joining, `{placeholders}`, and what may be shown in logs; and
//! turning pairs or structs into query and form fields.

use crate::client::Error;
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use reqwest::Url;
use serde::Serialize;
use serde_json::Value;

const UNRESERVED: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~');

/// `path` below `base`. A complete URL stays as it is.
pub(crate) fn join(base: Option<&str>, path: &str) -> String {
    let complete = path.starts_with("http://") || path.starts_with("https://") || path.starts_with("{+");
    match base {
        Some(base) if !complete => {
            if path.is_empty() || path.starts_with('?') {
                format!("{base}{path}")
            } else {
                format!("{}/{}", base.trim_end_matches('/'), path.trim_start_matches('/'))
            }
        }
        _ => path.to_string(),
    }
}

/// Fill `{name}` (encoded as one path segment) and `{+name}` (as it is).
pub(crate) fn expand(template: &str, values: &[(String, String)]) -> Result<String, Error> {
    let segments = template.split('/').map(|s| expand_segment(s, values)).collect::<Result<Vec<_>, _>>()?;
    Ok(segments.join("/"))
}

fn expand_segment(segment: &str, values: &[(String, String)]) -> Result<String, Error> {
    let (mut out, mut rest, mut filled) = (String::new(), segment, false);
    while let Some(start) = rest.find('{') {
        let after = &rest[start + 1..];
        let Some((name, tail)) = after.split_once('}').filter(|(n, _)| is_placeholder(n)) else {
            out.push_str(&rest[..=start]);
            rest = after;
            continue;
        };
        out.push_str(&rest[..start]);
        let (key, raw) = match name.strip_prefix('+') {
            Some(key) => (key, true),
            None => (name, false),
        };
        let value = values.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v).ok_or_else(|| {
            Error::invalid(format!("The URL has a {{{name}}} but no value for it: add `.url_parameters([(\"{key}\", value)])`"))
        })?;
        if raw {
            out.push_str(value);
        } else {
            out.extend(utf8_percent_encode(value, UNRESERVED));
            filled = true;
        }
        rest = tail;
    }
    out.push_str(rest);
    // `.` and `..` can't be encoded: servers and URL parsers read them as
    // "this folder" and "the folder above" either way.
    let path = out.split(['?', '#']).next().unwrap_or_default();
    if filled && matches!(path, "." | "..") {
        return Err(Error::invalid(format!("`{path}` can't be used as a part of the URL's path")));
    }
    Ok(out)
}

fn is_placeholder(name: &str) -> bool {
    let name = name.strip_prefix('+').unwrap_or(name);
    name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

pub(crate) fn parse(url: &str) -> Result<Url, Error> {
    let parsed = Url::parse(url).map_err(|e| e.to_string()).and_then(|u| match u.scheme() {
        "http" | "https" => Ok(u),
        other => Err(format!("`{other}:` is not supported")),
    });
    parsed.map_err(|e| {
        // Only the part before a query, and without a user name and password.
        let safe = url.split(['?', '#']).next().unwrap_or_default();
        let safe = safe.rsplit('@').next().unwrap_or_default();
        Error::invalid(format!("`{safe}` is not a complete URL like https://example.com/path ({e})"))
    })
}

/// The URL for logs and messages: no user name, password or query, and with
/// `redact` only the scheme and host.
pub(crate) fn shown(url: &Url, redact: bool) -> String {
    let mut out = format!("{}://{}", url.scheme(), url.host_str().unwrap_or_default());
    if let Some(port) = url.port() {
        out.push_str(&format!(":{port}"));
    }
    if !redact {
        out.push_str(url.path());
    }
    out
}

/// Fields from pairs (`[("page", 2)]`), a `json!` object or a struct. Empty
/// values (`None`) are left out; a list repeats the field.
pub(crate) fn fields(input: impl Serialize) -> Result<Vec<(String, String)>, Error> {
    let wrong = || Error::invalid("Fields must be pairs like [(\"page\", 2)], a json! object or a struct");
    let mut out = Vec::new();
    match serde_json::to_value(input).map_err(|e| Error::invalid(format!("The fields can't be read: {e}")))? {
        Value::Null => {}
        Value::Object(map) => {
            for (name, value) in map {
                push(&mut out, name, value)?;
            }
        }
        Value::Array(pairs) => {
            for pair in pairs {
                let Value::Array(pair) = pair else { return Err(wrong()) };
                let [name, value] = <[Value; 2]>::try_from(pair).map_err(|_| wrong())?;
                push(&mut out, text(&name).ok_or_else(wrong)?, value)?;
            }
        }
        _ => return Err(wrong()),
    }
    Ok(out)
}

fn push(out: &mut Vec<(String, String)>, name: String, value: Value) -> Result<(), Error> {
    let values = match value {
        Value::Null => return Ok(()),
        Value::Array(items) => items,
        one => vec![one],
    };
    for value in values {
        let value = text(&value).ok_or_else(|| Error::invalid(format!("The field `{name}` must be text, a number, true/false or a list of them")))?;
        out.push((name.clone(), value));
    }
    Ok(())
}

fn text(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fill(template: &str, value: &str) -> Result<String, Error> {
        expand(template, &[("id".into(), value.into())])
    }

    #[test]
    fn joins() {
        assert_eq!(join(Some("https://a.test/v1/"), "/users"), "https://a.test/v1/users");
        assert_eq!(join(Some("https://a.test/v1"), ""), "https://a.test/v1");
        assert_eq!(join(Some("https://a.test"), "https://b.test/x"), "https://b.test/x");
        assert_eq!(join(None, "https://b.test/x"), "https://b.test/x");
    }

    #[test]
    fn a_value_stays_one_segment() {
        assert_eq!(fill("https://a.test/u/{id}/x", "../admin?a=1#b").unwrap(), "https://a.test/u/..%2Fadmin%3Fa%3D1%23b/x");
        assert_eq!(fill("{+id}/x", "https://a.test/v1").unwrap(), "https://a.test/v1/x");
        for dots in [".", ".."] {
            assert!(fill("https://a.test/u/{id}", dots).is_err());
            assert!(fill("https://a.test/u/{id}?q=1", dots).is_err());
        }
        assert_eq!(fill("https://a.test/{id}.json", "..").unwrap(), "https://a.test/...json");
        assert_eq!(fill("https://a.test/?f={\"a\":{id}}", "7").unwrap(), "https://a.test/?f={\"a\":7}");
    }

    #[test]
    fn a_missing_value_says_what_to_add() {
        let e = expand("https://a.test/{user}", &[]).unwrap_err().to_string();
        assert!(e.contains(r#".url_parameters([("user", value)])"#), "{e}");
    }

    #[test]
    fn urls_are_shown_without_secrets() {
        let url = parse("https://ann:pw@a.test:8443/hook/secret?key=k").unwrap();
        assert_eq!(shown(&url, false), "https://a.test:8443/hook/secret");
        assert_eq!(shown(&url, true), "https://a.test:8443");
        let e = parse("ann:pw@a.test/x?key=k").unwrap_err().to_string();
        assert!(!e.contains("pw") && !e.contains("key"), "{e}");
    }

    #[test]
    fn reads_fields() {
        #[derive(Serialize)]
        struct Search {
            q: &'static str,
            page: Option<u32>,
            tags: Vec<&'static str>,
        }
        let of = |v: Vec<(String, String)>| v.into_iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&");
        assert_eq!(of(fields(Search { q: "a b", page: None, tags: vec!["x", "y"] }).unwrap()), "q=a b&tags=x&tags=y");
        assert_eq!(of(fields([("a", 1), ("b", 2)]).unwrap()), "a=1&b=2");
        assert_eq!(of(fields(json!({ "on": true, "n": 1.5, "none": null })).unwrap()), "on=true&n=1.5");
        assert!(fields(["a", "b"]).is_err());
        assert!(fields(json!({ "nested": { "a": 1 } })).is_err());
    }
}
