//! Full-text search with each database's own engine.
//!
//! | database   | query                                   | index                                         |
//! |------------|-----------------------------------------|-----------------------------------------------|
//! | PostgreSQL | `to_tsvector(..) @@ websearch_to_tsquery(..)`, ranked by `ts_rank` | GIN index on the same `to_tsvector` expression |
//! | MySQL      | `MATCH (..) AGAINST (.. IN NATURAL LANGUAGE MODE)` | `FULLTEXT` index on the columns              |
//! | SQLite     | FTS5 `MATCH`, ranked by `bm25`          | `{table}_fts` FTS5 table kept in sync by triggers |
//!
//! Create the index in a migration with [`Schema::search_index`](crate::Schema::search_index)
//! (or the raw SQL from [`index_statements`]):
//!
//! ```
//! use chyabrung_db::{Dialect, Schema};
//! let mut s = Schema::new(Dialect::Postgres);
//! s.search_index("posts", &["title", "body"]);
//! assert!(s.statements()[0].contains("USING GIN"));
//! ```
//!
//! Then search through a model with `#[model(searchable = ["title", "body"])]`:
//!
//! ```ignore
//! let hits = Post::on(&db).search("drum").limit(10).get().await?;
//! ```
//!
//! User input is always bound, never spliced into SQL. On SQLite it is also
//! rewritten so that FTS5 operators in it (`AND`, `*`, `"`, `-`) are treated
//! as plain words. PostgreSQL's `websearch_to_tsquery` understands
//! `"quoted phrases"`, `or` and `-excluded` words. PostgreSQL and SQLite stem
//! English words (`drums` matches `drum`); MySQL matches whole words only and
//! ignores words shorter than its `ft_min_word_len`/`innodb_ft_min_token_size`.

use crate::dialect::Dialect;
use crate::query::QueryBuilder;
use crate::value::Value;

/// The PostgreSQL text search configuration used for queries and indexes.
pub const PG_CONFIG: &str = "english";

/// The SQLite FTS5 table that mirrors `table`.
pub fn fts_table(table: &str) -> String {
    format!("{table}_fts")
}

/// The index name used on PostgreSQL and MySQL.
pub fn index_name(table: &str) -> String {
    format!("{table}_search_idx")
}

fn valid_ident(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn check(table: &str, key: &str, columns: &[&str]) -> Result<(), String> {
    if columns.is_empty() {
        return Err(format!("search on `{table}` needs at least one column"));
    }
    for c in columns.iter().chain([&key, &table]) {
        if !valid_ident(c) {
            return Err(format!("search: `{c}` is not a plain column/table name"));
        }
    }
    Ok(())
}

/// PostgreSQL document expression. Must be identical in the query and the
/// index so the planner uses the index.
fn pg_document(d: Dialect, columns: &[&str]) -> String {
    let parts: Vec<String> = columns.iter().map(|c| format!("coalesce({}, '')", d.quote_ident(c))).collect();
    format!("to_tsvector('{PG_CONFIG}', {})", parts.join(" || ' ' || "))
}

fn mysql_columns(d: Dialect, columns: &[&str]) -> String {
    columns.iter().map(|c| d.quote_ident(c)).collect::<Vec<_>>().join(", ")
}

/// Turn free text into an FTS5 query where every word is a literal term
/// (all terms must match). Returns `None` when there is nothing to search for.
pub fn sqlite_query(term: &str) -> Option<String> {
    let words: Vec<String> = term
        .split(|c: char| c.is_whitespace())
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()))
        .filter(|w| !w.is_empty())
        .map(|w| format!("\"{}\"", w.replace('"', "\"\"")))
        .collect();
    (!words.is_empty()).then(|| words.join(" "))
}

pub(crate) fn apply(qb: QueryBuilder, key: &str, columns: &[&str], term: &str) -> QueryBuilder {
    let table = qb.table_name().to_string();
    if let Err(e) = check(&table, key, columns) {
        return qb.with_error(e);
    }
    let term = term.trim();
    if term.is_empty() {
        return qb;
    }
    let d = qb.dialect();
    let q = |c: &str| d.quote_ident(c);
    match d {
        Dialect::Postgres => {
            // Qualify columns so joins can't make them ambiguous.
            let cols: Vec<String> = columns.iter().map(|c| format!("{table}.{c}")).collect();
            let cols: Vec<&str> = cols.iter().map(String::as_str).collect();
            let doc = pg_document(d, &cols);
            let tsq = format!("websearch_to_tsquery('{PG_CONFIG}', ?)");
            qb.where_raw(&format!("{doc} @@ {tsq}"), [Value::from(term)])
                .order_by_raw_bind(&format!("ts_rank({doc}, {tsq}) DESC"), [Value::from(term)])
        }
        Dialect::MySql => {
            let cols: Vec<String> = columns.iter().map(|c| format!("{table}.{c}")).collect();
            let cols: Vec<&str> = cols.iter().map(String::as_str).collect();
            let m = format!("MATCH ({}) AGAINST (? IN NATURAL LANGUAGE MODE)", mysql_columns(d, &cols));
            qb.where_raw(&m, [Value::from(term)]).order_by_raw_bind(&format!("{m} DESC"), [Value::from(term)])
        }
        Dialect::Sqlite => {
            let Some(fq) = sqlite_query(term) else {
                // Only punctuation: nothing can match.
                return qb.where_raw("1 = 0", []);
            };
            let fts = q(&fts_table(&table));
            let id = q(&format!("{table}.{key}"));
            qb.where_raw(&format!("{id} IN (SELECT rowid FROM {fts} WHERE {fts} MATCH ?)"), [Value::from(fq.clone())])
                .order_by_raw_bind(
                    &format!("(SELECT bm25({fts}) FROM {fts} WHERE {fts} MATCH ? AND rowid = {id}) ASC"),
                    [Value::from(fq)],
                )
        }
    }
}

/// DDL that creates the search index for `table` (see the module docs).
/// On SQLite, `key` must be the table's integer primary key; existing rows
/// are indexed immediately.
pub fn index_statements(d: Dialect, table: &str, key: &str, columns: &[&str]) -> Result<Vec<String>, String> {
    check(table, key, columns)?;
    let q = |c: &str| d.quote_ident(c);
    let idx = q(&index_name(table));
    Ok(match d {
        Dialect::Postgres => vec![format!("CREATE INDEX {idx} ON {} USING GIN ({})", q(table), pg_document(d, columns))],
        Dialect::MySql => vec![format!("ALTER TABLE {} ADD FULLTEXT INDEX {idx} ({})", q(table), mysql_columns(d, columns))],
        Dialect::Sqlite => {
            let fts_name = fts_table(table);
            let fts = q(&fts_name);
            let cols = columns.iter().map(|c| q(c)).collect::<Vec<_>>().join(", ");
            let new_vals = columns.iter().map(|c| format!("new.{}", q(c))).collect::<Vec<_>>().join(", ");
            let old_vals = columns.iter().map(|c| format!("old.{}", q(c))).collect::<Vec<_>>().join(", ");
            let t = q(table);
            let k = q(key);
            let insert = format!("INSERT INTO {fts}(rowid, {cols}) VALUES (new.{k}, {new_vals});");
            let remove = format!("INSERT INTO {fts}({fts}, rowid, {cols}) VALUES ('delete', old.{k}, {old_vals});");
            vec![
                format!(
                    "CREATE VIRTUAL TABLE {fts} USING fts5({cols}, content={}, content_rowid={}, tokenize='porter unicode61')",
                    d.literal(&Value::from(table)),
                    d.literal(&Value::from(key))
                ),
                format!("CREATE TRIGGER {} AFTER INSERT ON {t} BEGIN {insert} END", q(&format!("{fts_name}_ai"))),
                format!("CREATE TRIGGER {} AFTER DELETE ON {t} BEGIN {remove} END", q(&format!("{fts_name}_ad"))),
                format!("CREATE TRIGGER {} AFTER UPDATE ON {t} BEGIN {remove} {insert} END", q(&format!("{fts_name}_au"))),
                format!("INSERT INTO {fts}({fts}) VALUES ('rebuild')"),
            ]
        }
    })
}

/// DDL that removes what [`index_statements`] created.
pub fn drop_index_statements(d: Dialect, table: &str) -> Vec<String> {
    let q = |c: &str| d.quote_ident(c);
    match d {
        Dialect::Postgres => vec![format!("DROP INDEX IF EXISTS {}", q(&index_name(table)))],
        Dialect::MySql => vec![format!("ALTER TABLE {} DROP INDEX {}", q(table), q(&index_name(table)))],
        Dialect::Sqlite => {
            let fts = fts_table(table);
            let mut v: Vec<String> =
                ["ai", "ad", "au"].iter().map(|s| format!("DROP TRIGGER IF EXISTS {}", q(&format!("{fts}_{s}")))).collect();
            v.push(format!("DROP TABLE IF EXISTS {}", q(&fts)));
            v
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_query_quotes_every_word() {
        assert_eq!(sqlite_query("drum  circle").as_deref(), Some("\"drum\" \"circle\""));
        assert_eq!(sqlite_query("drum* AND \"x").as_deref(), Some("\"drum\" \"AND\" \"x\""));
        assert_eq!(sqlite_query("  -- ").as_deref(), None);
    }

    #[test]
    fn ddl_per_dialect() {
        let pg = index_statements(Dialect::Postgres, "posts", "id", &["title", "body"]).unwrap();
        assert_eq!(
            pg[0],
            "CREATE INDEX \"posts_search_idx\" ON \"posts\" USING GIN (to_tsvector('english', coalesce(\"title\", '') || ' ' || coalesce(\"body\", '')))"
        );
        let my = index_statements(Dialect::MySql, "posts", "id", &["title", "body"]).unwrap();
        assert_eq!(my[0], "ALTER TABLE `posts` ADD FULLTEXT INDEX `posts_search_idx` (`title`, `body`)");
        let lite = index_statements(Dialect::Sqlite, "posts", "id", &["title"]).unwrap();
        assert!(lite[0].starts_with("CREATE VIRTUAL TABLE \"posts_fts\" USING fts5(\"title\", content='posts'"));
        assert_eq!(lite.len(), 5);
        assert!(index_statements(Dialect::Sqlite, "posts", "id", &["ti tle"]).is_err());
        assert!(index_statements(Dialect::Sqlite, "posts", "id", &[]).is_err());
        assert_eq!(drop_index_statements(Dialect::Sqlite, "posts").len(), 4);
    }
}
