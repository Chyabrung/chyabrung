//! Finds slow habits in what a request asked the database: the same query for
//! every row, the same query twice, slow queries and very long lists.
//!
//! In development the findings are shown in the terminal, once each. Tests
//! check them with `assert_no_repeated_queries()`.

use crate::debug::{LoadedModel, Queries, QueryLog, QueryRecord};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

/// The same query this often is a query per row.
const REPEATED: usize = 5;
/// The same insert this often can be one insert.
const REPEATED_INSERTS: usize = 10;
const SLOW_MS: f64 = 200.0;
const MANY_ROWS: usize = 1000;

/// `chy dev` names a file here; findings are added to it for `chy optimize`.
pub const FINDINGS_FILE: &str = "CHY_FINDINGS";

/// What was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// One query per row of a list (N+1).
    PerRow,
    /// The same query with the same values.
    Duplicate,
    /// One insert per row.
    Inserts,
    /// A slow query.
    Slow,
    /// A query that returned very many rows.
    ManyRows,
}

/// Something that makes a request slower than it needs to be.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    /// Kind.
    pub kind: Kind,
    /// What happened.
    pub problem: String,
    /// What to do about it.
    pub fix: String,
    /// The SQL.
    pub sql: String,
    /// Your line that ran it, when known: `src/controllers/posts.rs:12`.
    pub at: Option<String>,
}

impl Finding {
    /// The finding as shown in the terminal.
    pub fn text(&self) -> String {
        let at = self.at.as_ref().map(|at| format!("\n  at:  {at}")).unwrap_or_default();
        format!("{}\n  sql: {}{at}\n  fix: {}", self.problem, self.sql, self.fix)
    }
}

/// SQL without quotes, to look for names in it.
fn plain(sql: &str) -> String {
    sql.replace(['"', '`'], "")
}

fn starts_with(sql: &str, word: &str) -> bool {
    sql.trim_start().get(..word.len()).is_some_and(|s| s.eq_ignore_ascii_case(word))
}

fn word_after<'a>(sql: &'a str, keyword: &str) -> Option<&'a str> {
    let mut words = sql.split_whitespace();
    words.find(|w| w.eq_ignore_ascii_case(keyword))?;
    words.next().map(|w| w.trim_matches(|c: char| !c.is_alphanumeric() && c != '_' && c != '.'))
}

/// The columns compared with a value: `WHERE posts.user_id = ?` → `user_id`.
fn compared(sql: &str) -> Vec<&str> {
    let words: Vec<&str> = sql.split_whitespace().collect();
    let Some(start) = words.iter().position(|w| w.eq_ignore_ascii_case("where")) else { return Vec::new() };
    words[start..]
        .windows(2)
        .filter(|w| w[1] == "=")
        .map(|w| w[0].rsplit('.').next().unwrap_or(w[0]).trim_matches('('))
        .collect()
}

/// The relation this query loads for one row of a loaded model.
fn relation<'a>(sql: &str, models: &'a [LoadedModel]) -> Option<(&'a str, &'a str)> {
    let table = word_after(sql, "from")?;
    let condition = sql.split_once(" WHERE ").map_or("", |(_, c)| c);
    models.iter().find_map(|m| {
        let found = m.relations.iter().find(|r| {
            condition.contains(&format!("{}.{} = ", r.table, r.column))
                || (r.table == table && condition.starts_with(&format!("{} = ", r.column)))
        })?;
        Some((m.name, found.name))
    })
}

fn is_internal(sql: &str) -> bool {
    ["information_schema", "sqlite_master", "pg_catalog", "chy_", "cache_key", "lock_key"].iter().any(|t| sql.contains(t))
}

/// The first line of the app itself in a trace.
fn app_line(trace: &std::backtrace::Backtrace) -> Option<String> {
    let here = std::env::current_dir().ok().map(|d| d.to_string_lossy().replace('\\', "/"));
    first_line(&trace.to_string(), here.as_deref())
}

fn first_line(trace: &str, here: Option<&str>) -> Option<String> {
    trace.lines().find_map(|line| {
        let path = line.trim().strip_prefix("at ")?.replace('\\', "/");
        let path = here.and_then(|h| path.strip_prefix(h)).map(|p| p.trim_start_matches('/')).unwrap_or(path.trim_start_matches("./"));
        // `src/posts.rs:12:9`, on Windows without the column.
        let place: Vec<&str> = path.splitn(3, ':').take(2).collect();
        (path.starts_with("src/") || path.starts_with("tests/")).then(|| place.join(":"))
    })
}

/// Look through the queries of one request.
pub fn check(queries: &Queries) -> Vec<Finding> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for query in &queries.all {
        if !seen.insert(query.sql.as_str()) || is_internal(&query.sql) {
            continue;
        }
        let same: Vec<(usize, &QueryRecord)> = queries.all.iter().enumerate().filter(|(_, q)| q.sql == query.sql).collect();
        let sql = plain(&query.sql);
        let mut add = |kind, problem: String, fix: String| {
            let at = same.iter().find_map(|(_, q)| q.trace.as_deref()).and_then(app_line);
            out.push(Finding { kind, problem, fix, sql: query.sql.clone(), at });
        };
        if starts_with(&sql, "insert") {
            if same.len() >= REPEATED_INSERTS {
                let table = word_after(&sql, "into").unwrap_or("table");
                add(
                    Kind::Inserts,
                    format!("{} rows were inserted one by one", same.len()),
                    format!("insert them together: db.table(\"{table}\").insert_many(&rows).await?"),
                );
            }
            continue;
        }
        if !starts_with(&sql, "select") {
            continue;
        }
        let table = word_after(&sql, "from").unwrap_or("table");
        let values: HashSet<u64> = same.iter().map(|(_, q)| q.values).collect();
        if same.len() >= REPEATED && values.len() > 1 {
            // `create` reads the new row back: that is the insert's finding.
            let inserts = queries.all.iter().filter(|q| {
                let sql = plain(&q.sql);
                starts_with(&sql, "insert") && word_after(&sql, "into") == Some(table)
            });
            if inserts.count() >= same.len() {
                continue;
            }
            let fix = match relation(&sql, &queries.models) {
                Some((model, name)) => format!("load `{name}` together with the list: {model}::with(&[\"{name}\"]), then read `.{name}`"),
                None => {
                    let column = compared(&sql).first().copied().unwrap_or("id").to_string();
                    format!("load them all in one query before the loop: .where_in(\"{column}\", values)")
                }
            };
            add(Kind::PerRow, format!("the same query on `{table}` ran {} times, once per row", same.len()), fix);
        } else if let Some(times) = duplicates(queries, &same) {
            add(
                Kind::Duplicate,
                format!("the same query on `{table}` ran {times} times with the same values"),
                "run it once and pass the result on".into(),
            );
        }
        if let Some((_, slow)) = same.iter().filter(|(_, q)| q.ms >= SLOW_MS).max_by(|a, b| a.1.ms.total_cmp(&b.1.ms)) {
            let columns = compared(&sql);
            let fix = if columns.is_empty() {
                "read fewer rows (.where_(..), .paginate(page, 20)) or keep the result in the cache".to_string()
            } else {
                format!("add an index in a migration, if there is none: table.index_on(&[\"{}\"])", columns.join("\", \""))
            };
            add(Kind::Slow, format!("a query on `{table}` took {:.0} ms", slow.ms), fix);
        }
        if let Some((_, long)) = same.iter().filter(|(_, q)| q.rows >= MANY_ROWS).max_by_key(|(_, q)| q.rows) {
            add(
                Kind::ManyRows,
                format!("a query on `{table}` returned {} rows", long.rows),
                "read one page at a time: .paginate(page, 20).await?, or .chunk(500, ..) to go through all rows".into(),
            );
        }
    }
    out
}

/// How often the most repeated values came back with no write in between
/// (after a write, reading again is right).
fn duplicates(queries: &Queries, same: &[(usize, &QueryRecord)]) -> Option<usize> {
    let mut most = 1;
    for (i, (start, first)) in same.iter().enumerate() {
        let until = queries.all[*start..].iter().position(|q| !starts_with(&q.sql, "select")).map_or(usize::MAX, |n| start + n);
        let times = same[i..].iter().filter(|(at, q)| *at < until && q.values == first.values).count();
        most = most.max(times);
    }
    (most > 1).then_some(most)
}

/// Show what a request could do better: once per query, after it was answered.
pub(crate) fn report(method: &http::Method, path: &str, log: &QueryLog) {
    static KNOWN: OnceLock<Mutex<HashSet<(Kind, String)>>> = OnceLock::new();
    let queries = log.queries();
    // A single quick query has nothing to find.
    if queries.all.len() < 2 && !queries.all.iter().any(|q| q.ms >= SLOW_MS || q.rows >= MANY_ROWS) {
        return;
    }
    let page = format!("{method} {path}");
    // Finding source lines reads debug info, which takes a moment.
    std::thread::spawn(move || {
        for finding in check(&queries) {
            let key = (finding.kind, finding.sql.clone());
            if !KNOWN.get_or_init(Mutex::default).lock().unwrap_or_else(|e| e.into_inner()).insert(key) {
                continue;
            }
            tracing::warn!("{page}: {}", finding.text());
            save(&page, &finding);
        }
    });
}

/// A finding with the page it was seen on, one per line in the findings file.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Saved {
    /// `GET /posts`
    pub page: String,
    /// The finding.
    pub finding: Finding,
}

fn save(page: &str, finding: &Finding) {
    use std::io::Write;
    let Some(file) = std::env::var_os(FINDINGS_FILE) else { return };
    let Ok(mut line) = serde_json::to_string(&Saved { page: page.into(), finding: finding.clone() }) else { return };
    line.push('\n');
    let written = std::fs::OpenOptions::new().create(true).append(true).open(&file).and_then(|mut f| f.write_all(line.as_bytes()));
    if let Err(e) = written {
        tracing::debug!("cannot write {}: {e}", file.to_string_lossy());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::debug::LoadedRelation;

    fn run(all: &[(&str, u64)]) -> Queries {
        Queries { all: all.iter().map(|(sql, v)| QueryRecord::new(*sql, *v, 1, 1.0)).collect(), models: Vec::new() }
    }

    const USER: &str = "SELECT * FROM \"users\" WHERE \"users\".\"id\" = ? LIMIT 1";

    #[test]
    fn names_the_relation_that_was_loaded_row_by_row() {
        let mut q = run(&[(USER, 1), (USER, 2), (USER, 3), (USER, 4), (USER, 5)]);
        assert!(check(&q)[0].fix.contains(".where_in(\"id\", values)"), "{:?}", check(&q));
        q.models.push(LoadedModel { name: "Post", relations: vec![LoadedRelation { name: "author", table: "users", column: "id".into() }] });
        let found = check(&q);
        assert_eq!((found.len(), found[0].kind), (1, Kind::PerRow));
        assert!(found[0].fix.contains("Post::with(&[\"author\"])"), "{}", found[0].fix);
    }

    #[test]
    fn finds_the_line_of_the_app() {
        let trace = "  0: std::x\n     at /rustc/abc/library/std/src/x.rs:1:2\n  1: app::home\n";
        let at = |line: &str| first_line(&format!("{trace}     at {line}\n"), Some("/work/app"));
        for line in ["./src/home.rs:12:9", ".\\src\\home.rs:12", "/work/app/src/home.rs:12:9"] {
            assert_eq!(at(line).as_deref(), Some("src/home.rs:12"), "{line}");
        }
        assert_eq!(at("/other/src/home.rs:12:9"), None);
    }

    #[test]
    fn a_few_different_reads_are_fine() {
        assert!(check(&run(&[(USER, 1), (USER, 2), (USER, 3)])).is_empty());
    }

    #[test]
    fn duplicates_unless_something_was_written() {
        assert_eq!(check(&run(&[(USER, 1), (USER, 1)]))[0].kind, Kind::Duplicate);
        assert!(check(&run(&[(USER, 1), ("UPDATE users SET name = ?", 9), (USER, 1)])).is_empty());
    }

    #[test]
    fn creating_rows_is_one_finding() {
        let insert = "INSERT INTO \"users\" (\"name\") VALUES (?)";
        let all: Vec<(&str, u64)> = (0..12).flat_map(|i| [(insert, i), (USER, i)]).collect();
        let found = check(&run(&all));
        assert_eq!(found.iter().map(|f| f.kind).collect::<Vec<_>>(), [Kind::Inserts]);
    }

    #[test]
    fn slow_queries_and_long_lists() {
        let q = Queries { all: vec![QueryRecord::new("SELECT * FROM posts WHERE slug = ? AND lang = ?", 1, 5000, 900.0)], models: Vec::new() };
        let found = check(&q);
        assert_eq!(found.iter().map(|f| f.kind).collect::<Vec<_>>(), [Kind::Slow, Kind::ManyRows]);
        assert!(found[0].fix.contains("index_on(&[\"slug\", \"lang\"])"), "{}", found[0].fix);
    }
}
