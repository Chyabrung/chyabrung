//! Do the models match their tables? `chy dev` compares them each time the
//! app has started, and `chy doctor` when asked.

use crate::source::{self, Field, TableModel};
use crate::util::{ok, CliResult};
use chyabrung_db::{Db, Dialect, Value};
use std::ffi::OsString;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A column as the database has it.
#[derive(Debug, Clone, serde::Deserialize)]
struct Column {
    table_name: String,
    column_name: String,
    data_type: String,
    /// NULL is allowed.
    nullable: i64,
    /// The database fills it when an insert leaves it out.
    filled: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Integer,
    Float,
    Bool,
    Text,
}

/// The kind of a column, when it is certain. SQLite and MySQL keep booleans
/// in numbers, and dates and exact numbers are read in several ways.
fn column_kind(declared: &str) -> Option<Kind> {
    let name = declared.to_ascii_lowercase();
    match name.split(['(', ' ']).next().unwrap_or_default() {
        "int" | "integer" | "bigint" | "smallint" | "mediumint" => Some(Kind::Integer),
        "real" | "double" | "float" => Some(Kind::Float),
        "bool" | "boolean" => Some(Kind::Bool),
        "text" | "varchar" | "character" | "char" | "longtext" | "mediumtext" | "tinytext" => Some(Kind::Text),
        _ => None,
    }
}

fn field_kind(ty: &str) -> Option<Kind> {
    match ty {
        "i8" | "i16" | "i32" | "i64" | "u8" | "u16" | "u32" | "u64" | "usize" | "isize" => Some(Kind::Integer),
        "f32" | "f64" => Some(Kind::Float),
        "bool" => Some(Kind::Bool),
        "String" => Some(Kind::Text),
        _ => None,
    }
}

fn is_mismatch(field: &Field, column: &Column) -> bool {
    // A date column can't hold days such as 2083-02-31.
    if field.ty == "BsDate" {
        return column_kind(&column.data_type) != Some(Kind::Text);
    }
    let (Some(field), Some(column)) = (field_kind(&field.ty), column_kind(&column.data_type)) else { return false };
    !matches!((field, column), (Kind::Float, Kind::Integer) | (Kind::Bool, Kind::Integer)) && field != column
}

/// A difference between a model and its table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// `Post.subtitle` or `Post`.
    pub what: String,
    pub detail: String,
}

/// What does not match. `made` are the tables and columns of the migrations.
fn compare(models: &[TableModel], columns: &[Column], made: &[(String, String)]) -> Vec<Problem> {
    let mut out = Vec::new();
    for m in models {
        let table: Vec<&Column> = columns.iter().filter(|c| c.table_name.eq_ignore_ascii_case(&m.table)).collect();
        let mut add = |field: Option<&str>, detail: String| {
            let what = field.map_or(m.name.clone(), |f| format!("{}.{f}", m.name));
            out.push(Problem { what: format!("{what} ({}:{})", m.path, m.line), detail });
        };
        if table.is_empty() {
            let fix = if made.iter().any(|(t, _)| *t == m.table) { "run `chy db:migrate`".to_string() } else { format!("run `chy make:migration create_{}_table`", m.table) };
            add(None, format!("the database has no table `{}`: {fix}", m.table));
            continue;
        }
        for f in &m.fields {
            let Some(column) = table.iter().find(|c| c.column_name.eq_ignore_ascii_case(&f.name)) else {
                let fix = if made.contains(&(m.table.clone(), f.name.clone())) {
                    "its migration was changed after it had run. Add a new migration, or run `chy db:fresh` to start again without the data".to_string()
                } else {
                    format!("run `chy make:migration add_{}_to_{}_table`, or mark the field #[not_column]", f.name, m.table)
                };
                add(Some(&f.name), format!("the table `{}` has no such column: {fix}", m.table));
                continue;
            };
            if is_mismatch(f, column) {
                add(Some(&f.name), format!("the field is {}, but the column is {}", f.ty, column.data_type.to_lowercase()));
            } else if column.nullable == 1 && !f.optional && f.name != m.primary_key {
                add(Some(&f.name), format!("the column can be NULL, which the field can't hold: make it Option<{}>, or the column required", f.ty));
            }
        }
        for c in table.iter().filter(|c| c.nullable == 0 && c.filled == 0) {
            if !m.fields.iter().any(|f| f.name.eq_ignore_ascii_case(&c.column_name)) {
                add(None, format!("the column `{}.{}` is required, but the model has no such field: creating one fails", m.table, c.column_name));
            }
        }
    }
    out
}

async fn columns(db: &Db) -> CliResult<Vec<Column>> {
    let sql = match db.dialect() {
        Dialect::Postgres => {
            "SELECT table_name::text AS table_name, column_name::text AS column_name, data_type::text AS data_type, \
             (CASE WHEN is_nullable = 'YES' THEN 1 ELSE 0 END)::bigint AS nullable, \
             (CASE WHEN column_default IS NOT NULL OR is_identity = 'YES' OR is_generated = 'ALWAYS' THEN 1 ELSE 0 END)::bigint AS filled \
             FROM information_schema.columns WHERE table_schema = ANY(current_schemas(false))"
        }
        Dialect::MySql => {
            "SELECT CAST(table_name AS CHAR) AS table_name, CAST(column_name AS CHAR) AS column_name, CAST(data_type AS CHAR) AS data_type, \
             CAST(is_nullable = 'YES' AS SIGNED) AS nullable, \
             CAST(column_default IS NOT NULL OR extra LIKE '%auto_increment%' OR extra LIKE '%GENERATED%' AS SIGNED) AS filled \
             FROM information_schema.columns WHERE table_schema = DATABASE()"
        }
        Dialect::Sqlite => {
            "SELECT m.name AS table_name, p.name AS column_name, p.type AS data_type, \
             CASE WHEN p.\"notnull\" = 1 OR p.pk > 0 THEN 0 ELSE 1 END AS nullable, \
             CASE WHEN p.dflt_value IS NOT NULL OR p.pk > 0 THEN 1 ELSE 0 END AS filled \
             FROM sqlite_master m JOIN pragma_table_info(m.name) p WHERE m.type IN ('table', 'view')"
        }
    };
    db.select(sql, Vec::<Value>::new()).await.map_err(|e| e.message().to_string())
}

/// The models of the app in the current folder.
pub fn models() -> Vec<TableModel> {
    let sources = source::read("src");
    // Those models live in another database for each tenant.
    if sources.iter().any(|s| s.mentions("TenantDatabases")) {
        return Vec::new();
    }
    source::table_models(&sources)
}

/// Compare the models with the tables of `db`.
pub async fn check(db: &Db, models: &[TableModel]) -> CliResult<Vec<Problem>> {
    Ok(compare(models, &columns(db).await?, &source::migration_columns().all))
}

// ---- chy dev ------------------------------------------------------------------------

/// Checks the models in the background each time the app has started.
#[derive(Clone, Default)]
pub struct Watch {
    /// Goes up with every start: older checks give up.
    turn: Arc<AtomicU64>,
    /// What was shown last. The same is not shown again.
    shown: Arc<Mutex<Vec<Problem>>>,
}

impl Watch {
    /// Check once the app answers: its migrations have run by then.
    pub fn app_started(&self, start_env: Vec<(OsString, OsString)>) {
        let turn = self.turn.fetch_add(1, Ordering::SeqCst) + 1;
        let watch = self.clone();
        std::thread::spawn(move || {
            let models = models();
            let env = crate::deploy::env::Env::for_development(&start_env);
            let Some(url) = env.database_url().ok().filter(|u| !models.is_empty() && !u.contains(":memory:")) else { return };
            let port = env.get("APP_PORT").and_then(|p| p.parse().ok()).unwrap_or_else(crate::upgrade::app_port);
            let start = Instant::now();
            while std::net::TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(500)).is_err() {
                if start.elapsed() > Duration::from_secs(60) || watch.turn.load(Ordering::SeqCst) != turn {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            let found = crate::db::runtime().and_then(|rt| {
                rt.block_on(async {
                    let db = Db::connect(&url).await.map_err(|e| e.message().to_string())?;
                    let found = check(&db, &models).await;
                    db.close().await;
                    found
                })
            });
            let Ok(found) = found else { return };
            if watch.turn.load(Ordering::SeqCst) == turn {
                watch.show(found);
            }
        });
    }

    fn show(&self, found: Vec<Problem>) {
        let Ok(mut shown) = self.shown.lock() else { return };
        if *shown == found {
            return;
        }
        for p in found.iter().filter(|p| !shown.contains(p)) {
            println!("\x1b[33m!\x1b[0m {} — {}", p.what, p.detail);
        }
        if found.is_empty() {
            ok("the models match their tables again");
        }
        *shown = found;
    }
}

/// For `chy doctor`: `None` when the app has no models.
pub async fn doctor(db: &Db) -> Option<CliResult<Vec<Problem>>> {
    let models = models();
    if models.is_empty() || !Path::new("migrations").is_dir() {
        return None;
    }
    Some(check(db, &models).await)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODEL: &str = r#"
        #[model]
        pub struct Post {
            pub id: i64,
            pub title: String,
            pub subtitle: Option<String>,
            pub views: String,
            pub score: f64,
            pub live: bool,
            pub note: String,
            pub created_at: Option<Timestamp>,
            #[has_many] pub comments: Vec<Comment>,
            pub comments_count: Option<i64>,
            pub comments_max_id: Option<i64>,
            #[morph_to(name = "about")] pub topic: Option<Topic>,
            #[not_column] pub extra: String,
        }
        #[model(table = "people")]
        pub struct Person { #[primary_key] pub code: i64 }
        #[cfg(test)]
        mod tests { #[model] struct Fake { id: i64 } }
    "#;

    async fn problems(db: &Db, id: &str) -> Vec<String> {
        let source = source::Source::parse("src/models/post.rs", MODEL).unwrap();
        let models = source::table_models(&[source]);
        assert_eq!(models.iter().map(|m| m.table.as_str()).collect::<Vec<_>>(), ["posts", "people"]);
        db.execute("DROP TABLE IF EXISTS posts", Vec::<Value>::new()).await.unwrap();
        let table = format!(
            "CREATE TABLE posts (id {id}, title VARCHAR(255) NOT NULL, views BIGINT NOT NULL, score BIGINT NOT NULL, live BOOLEAN NOT NULL, \
             note TEXT, created_at VARCHAR(40), slug VARCHAR(255) NOT NULL, state VARCHAR(20) NOT NULL DEFAULT 'new')"
        );
        db.execute(&table, Vec::<Value>::new()).await.unwrap();
        let made = [("people".to_string(), "code".to_string())];
        let found = compare(&models, &columns(db).await.unwrap(), &made);
        db.execute("DROP TABLE posts", Vec::<Value>::new()).await.unwrap();
        found.into_iter().map(|p| format!("{} {}", p.what, p.detail)).collect()
    }

    fn verify(found: &[String]) {
        let has = |a: &str, b: &str| assert!(found.iter().any(|f| f.starts_with(a) && f.contains(b)), "{a} {b}: {found:#?}");
        has("Post.subtitle (src/models/post.rs:3)", "chy make:migration add_subtitle_to_posts_table");
        has("Post.views", "the field is String, but the column is");
        has("Post.note", "make it Option<String>");
        has("Post (", "`posts.slug` is required");
        has("Person (", "no table `people`: run `chy db:migrate`");
        assert_eq!(found.len(), 5, "{found:#?}");
    }

    #[tokio::test]
    async fn finds_differences_on_sqlite() {
        verify(&problems(&Db::memory().await.unwrap(), "INTEGER PRIMARY KEY AUTOINCREMENT").await);
    }

    #[tokio::test]
    async fn finds_differences_on_postgres() {
        let Ok(url) = std::env::var("CHY_TEST_POSTGRES_URL") else { return eprintln!("skipped: set CHY_TEST_POSTGRES_URL") };
        verify(&problems(&Db::connect(&url).await.unwrap(), "BIGSERIAL PRIMARY KEY").await);
    }

    #[tokio::test]
    async fn finds_differences_on_mysql() {
        let Ok(url) = std::env::var("CHY_TEST_MYSQL_URL") else { return eprintln!("skipped: set CHY_TEST_MYSQL_URL") };
        verify(&problems(&Db::connect(&url).await.unwrap(), "BIGINT AUTO_INCREMENT PRIMARY KEY").await);
    }

    #[test]
    fn a_bs_date_needs_a_text_column() {
        let source = source::Source::parse("src/a.rs", "#[model] struct Bill { id: i64, due_on: BsDate }").unwrap();
        let models = source::table_models(&[source]);
        let found = |due_on: &str| {
            let column = |name: &str, ty: &str| Column { table_name: "bills".into(), column_name: name.into(), data_type: ty.into(), nullable: 0, filled: 0 };
            compare(&models, &[column("id", "bigint"), column("due_on", due_on)], &[]).len()
        };
        assert_eq!((found("character varying"), found("date")), (0, 1));
    }

    #[test]
    fn a_changed_migration_is_explained() {
        let source = source::Source::parse("src/a.rs", "#[model] struct Tag { id: i64, name: String }").unwrap();
        let id = Column { table_name: "tags".into(), column_name: "id".into(), data_type: "bigint".into(), nullable: 0, filled: 1 };
        let found = compare(&source::table_models(&[source]), &[id], &[("tags".into(), "name".into())]);
        assert!(found.len() == 1 && found[0].detail.contains("chy db:fresh"), "{found:?}");
    }
}
