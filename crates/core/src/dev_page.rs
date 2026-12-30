//! HTML error pages: detailed in development, minimal in production.

use crate::error::ErrorReport;
use http::Method;

/// Escape text for HTML.
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// Serialize `value` as JSON that is safe to place inside a `<script>` tag.
///
/// Plain JSON can contain `</script>` or `<!--`, which end or change the
/// script element, so `<`, `>` and `&` (and the line separators U+2028 and
/// U+2029, which break older JavaScript parsers) are written as `\u` escapes.
/// The result is still valid JSON and a valid JavaScript expression.
pub fn script_json<T: serde::Serialize + ?Sized>(value: &T) -> String {
    let json = serde_json::to_string(value).unwrap_or_else(|_| "null".into());
    let mut out = String::with_capacity(json.len());
    for c in json.chars() {
        match c {
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '&' => out.push_str("\\u0026"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c => out.push(c),
        }
    }
    out
}

fn hint(report: &ErrorReport) -> &'static str {
    match report.status.as_u16() {
        404 => "Check the URL, or register the route with <code>App::get(\"/path\", handler)</code>. <code>App::routes()</code> lists every registered route.",
        405 => "The path exists but not for this method. Check the <code>Allow</code> header for supported methods.",
        415 => "Send the right <code>Content-Type</code> header (e.g. <code>application/json</code> for <code>Json&lt;T&gt;</code>).",
        422 => "The request was understood but failed validation. See the details below.",
        419 => "The CSRF token is missing or invalid. Include <code>_token</code> in forms or the <code>X-CSRF-Token</code> header.",
        500 => "An unexpected error occurred in your handler. The source chain below shows where it came from.",
        _ => "",
    }
}

/// Render an error page.
pub fn render(report: &ErrorReport, method: &Method, path: &str, dev: bool) -> String {
    render_with_queries(report, method, path, dev, &[])
}

/// Render an error page including the SQL queries the request ran (development only).
pub fn render_with_queries(
    report: &ErrorReport,
    method: &Method,
    path: &str,
    dev: bool,
    queries: &[crate::debug::QueryRecord],
) -> String {
    let status = report.status.as_u16();
    let reason = report.status.canonical_reason().unwrap_or("Error");
    if !dev {
        let msg = if report.status.is_server_error() { reason.to_string() } else { report.message.clone() };
        return format!(
            "<!doctype html><html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{status} {reason}</title><style>body{{font-family:system-ui,sans-serif;display:grid;place-items:center;min-height:100vh;margin:0;background:#fafaf9;color:#1c1917}}h1{{font-size:4rem;margin:0}}p{{color:#57534e}}</style></head><body><main style=\"text-align:center\"><h1>{status}</h1><p>{}</p></main></body></html>",
            escape(&msg)
        );
    }
    let sources: String = report
        .sources
        .iter()
        .enumerate()
        .map(|(i, s)| format!("<li><span class=\"n\">{i}</span>{}</li>", escape(s)))
        .collect();
    let details = report
        .details
        .as_ref()
        .and_then(|d| serde_json::to_string_pretty(d).ok())
        .map(|d| format!("<h2>Details</h2><pre>{}</pre>", escape(&d)))
        .unwrap_or_default();
    let query_block = if queries.is_empty() {
        String::new()
    } else {
        let total: f64 = queries.iter().map(|q| q.ms).sum();
        let items: String = queries
            .iter()
            .enumerate()
            .map(|(i, q)| format!("<li><span class=\"n\">{}</span><code>{}</code> <span class=\"ms\">{:.2} ms</span></li>", i + 1, escape(&q.sql), q.ms))
            .collect();
        format!("<h2>Queries ({} · {:.2} ms)</h2><ol>{items}</ol>", queries.len(), total)
    };
    let hint = hint(report);
    let hint = if hint.is_empty() { String::new() } else { format!("<p class=\"hint\">💡 {hint}</p>") };
    format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>{status} {reason} · Chyabrung</title>
<style>
body{{font-family:ui-sans-serif,system-ui,sans-serif;margin:0;background:#0c0a09;color:#e7e5e4}}
header{{background:linear-gradient(135deg,#b91c1c,#7c2d12);padding:2rem 3rem}}
header .s{{font-size:.85rem;letter-spacing:.1em;text-transform:uppercase;opacity:.8}}
header h1{{margin:.3rem 0 0;font-size:1.8rem}}
main{{padding:2rem 3rem;max-width:960px}}
code,pre{{font-family:ui-monospace,Menlo,Consolas,monospace}}
pre{{background:#1c1917;padding:1rem;border-radius:8px;overflow:auto}}
.hint{{background:#1c1917;border-left:4px solid #f59e0b;padding:.8rem 1rem;border-radius:4px}}
ol{{list-style:none;padding:0}} li{{background:#1c1917;margin:.4rem 0;padding:.6rem .8rem;border-radius:6px}}
.n{{display:inline-block;width:1.6rem;color:#a8a29e}} .ms{{color:#a8a29e;float:right}}
table td{{padding:.2rem 1rem .2rem 0}} footer{{padding:1rem 3rem;color:#78716c;font-size:.8rem}}
</style></head><body>
<header><div class="s">{status} {reason} · <code>{code}</code></div><h1>{message}</h1></header>
<main>{hint}
<table><tr><td>Request</td><td><code>{method} {path}</code></td></tr></table>
{source_block}{details}{query_block}
</main><footer>{icon} Chyabrung development error page — shown because APP_ENV=development. Production responses never include these details.</footer></body></html>"#,
        icon = include_str!("icon.svg"),
        code = escape(&report.code),
        message = escape(&report.message),
        method = escape(method.as_str()),
        path = escape(path),
        source_block = if sources.is_empty() { String::new() } else { format!("<h2>Caused by</h2><ol>{sources}</ol>") },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_json_cannot_close_the_script_tag() {
        let s = script_json("</script><script>alert(1)</script><!-- & \u{2028}");
        assert!(!s.contains('<') && !s.contains('>') && !s.contains('&'));
        assert!(!s.contains('\u{2028}'));
        let back: String = serde_json::from_str(&s).unwrap();
        assert_eq!(back, "</script><script>alert(1)</script><!-- & \u{2028}");
    }

    #[test]
    fn escapes_and_renders() {
        let r = ErrorReport {
            status: http::StatusCode::NOT_FOUND,
            code: "not_found".into(),
            message: "<script>".into(),
            sources: vec![],
            details: None,
        };
        let html = render(&r, &Method::GET, "/x", true);
        assert!(html.contains("&lt;script&gt;"));
        assert!(!html.contains("<script>"));
        let prod = render(&r, &Method::GET, "/x", false);
        assert!(prod.contains("404"));
        let q = [crate::debug::QueryRecord::new("SELECT * FROM users WHERE id = $1", 1, 1, 1.5)];
        let html = render_with_queries(&r, &Method::GET, "/x", true, &q);
        assert!(html.contains("Queries (1"));
        assert!(html.contains("SELECT * FROM users"));
        assert!(!render_with_queries(&r, &Method::GET, "/x", false, &q).contains("SELECT"));
    }
}
