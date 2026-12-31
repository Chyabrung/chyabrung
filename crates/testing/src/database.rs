//! A database of its own for every test.

use chyabrung_core::reexports::tracing;
use chyabrung_core::test_run::TestRun;
use chyabrung_core::Result;
use chyabrung_db::{Db, DbOptions, Dialect, Migrator};
use futures_util::future::{BoxFuture, FutureExt};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::time::{SystemTime, UNIX_EPOCH};

const PREFIX: &str = "chy_test_";

/// A fresh, empty database: in memory (SQLite), or on the server in
/// `TEST_DATABASE_URL`, from the environment or `.env`.
pub async fn test_db() -> Db {
    chyabrung_core::config::load_dotenv();
    match std::env::var("TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => test_db_on(url.trim()).await,
        _ => test_db_on("sqlite::memory:").await,
    }
}

/// Like [`test_db`], with the tables of the app.
pub async fn test_db_with(migrator: &Migrator) -> Db {
    let db = test_db().await;
    let ran: BoxFuture<'_, Result<Vec<String>>> = migrator.run(&db).boxed();
    if let Err(e) = ran.await {
        panic!("test_db_with: migrations failed: {}", e.message());
    }
    db
}

/// A fresh, empty database on this PostgreSQL or MySQL server, for a test of
/// something only that server can do. The database named in `url` is only
/// used to connect: its tables are not touched. The new one is deleted when
/// the `#[chyabrung::test]` ends.
pub async fn test_db_on(url: &str) -> Db {
    // Boxed, so that a test with several databases does not reach the
    // compiler's limit for futures in futures.
    let made: BoxFuture<'_, Result<Db>> = create(url).boxed();
    match made.await {
        Ok(db) => db,
        Err(e) => panic!("no database for this test: {}", e.message()),
    }
}

fn seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

async fn create(url: &str) -> Result<Db> {
    static LEFT_OVER: Once = Once::new();
    static NEXT: AtomicU32 = AtomicU32::new(0);
    if Dialect::from_url(url) == Some(Dialect::Sqlite) {
        return Db::memory().await;
    }
    let server = Db::connect_with(url, options(1)).await?;
    let mut sweep = false;
    LEFT_OVER.call_once(|| sweep = true);
    if sweep {
        delete_left_over(&server).await?;
    }
    let name = format!(
        "{PREFIX}{}_{}_{}",
        seconds(),
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    server
        .execute_script(&format!("CREATE DATABASE {name}"))
        .await?;
    server.close().await;
    if let Some(test) = TestRun::current() {
        let made = test.get::<Made>().unwrap_or_else(|| {
            let made = Arc::new(Made {
                url: url.to_string(),
                names: Mutex::default(),
            });
            test.set(made.clone());
            made
        });
        made.names
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(name.clone());
    }
    Db::connect_with(&with_database(url, &name), options(5)).await
}

/// Few connections: many tests run at the same time.
fn options(max_connections: u32) -> DbOptions {
    DbOptions {
        max_connections,
        ..DbOptions::default()
    }
}

/// `url` with another database name.
fn with_database(url: &str, name: &str) -> String {
    let (address, query) = match url.split_once('?') {
        Some((a, q)) => (a, format!("?{q}")),
        None => (url, String::new()),
    };
    let host = address.find("://").map_or(0, |i| i + 3);
    let end = address[host..]
        .find('/')
        .map_or(address.len(), |i| host + i);
    format!("{}/{name}{query}", &address[..end])
}

async fn delete(server: &Db, name: &str) -> Result<()> {
    let force = if server.dialect() == Dialect::Postgres {
        " WITH (FORCE)"
    } else {
        ""
    };
    server
        .execute_script(&format!("DROP DATABASE IF EXISTS {name}{force}"))
        .await
}

/// Databases of tests that were stopped before they could delete them.
async fn delete_left_over(server: &Db) -> Result<()> {
    #[derive(serde::Deserialize)]
    struct Named {
        name: String,
    }
    let list = match server.dialect() {
        Dialect::Postgres => "SELECT datname::text AS name FROM pg_database",
        _ => "SELECT CAST(schema_name AS CHAR) AS name FROM information_schema.schemata",
    };
    let all: Vec<Named> = server
        .select(list, Vec::<chyabrung_db::Value>::new())
        .await?;
    for db in all {
        if is_left_over(&db.name, seconds()) {
            // Another test program may be deleting it too.
            let _ = delete(server, &db.name).await;
        }
    }
    Ok(())
}

fn is_left_over(name: &str, now: u64) -> bool {
    let made = name
        .strip_prefix(PREFIX)
        .and_then(|n| n.split('_').next())
        .and_then(|n| n.parse::<u64>().ok());
    made.is_some_and(|made| made + 3600 < now)
}

/// The databases of one test. Deletes them when the test ends, also when it failed.
struct Made {
    url: String,
    names: Mutex<Vec<String>>,
}

impl Drop for Made {
    fn drop(&mut self) {
        let names = std::mem::take(self.names.get_mut().unwrap_or_else(|e| e.into_inner()));
        let url = std::mem::take(&mut self.url);
        // A thread, because the runtime of the test is ending.
        let _ = std::thread::spawn(move || {
            // Deleting takes long enough to be logged as a slow query.
            let _quiet =
                tracing::subscriber::set_default(tracing::subscriber::NoSubscriber::default());
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            runtime.block_on(async {
                let Ok(server) = Db::connect_with(&url, options(1)).await else {
                    return;
                };
                for name in names {
                    if let Err(e) = delete(&server, &name).await {
                        eprintln!("the test database {name} was not deleted: {}", e.message());
                    }
                }
                server.close().await;
            });
        })
        .join();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_only_the_database_name() {
        assert_eq!(
            with_database("postgres://a:b@localhost:5432/app", "x"),
            "postgres://a:b@localhost:5432/x"
        );
        assert_eq!(
            with_database("mysql://a@db/app?ssl-mode=DISABLED", "x"),
            "mysql://a@db/x?ssl-mode=DISABLED"
        );
        assert_eq!(
            with_database("postgres://localhost", "x"),
            "postgres://localhost/x"
        );
    }

    #[test]
    fn deletes_only_old_test_databases() {
        assert!(is_left_over("chy_test_1000_7_0", 9000));
        assert!(!is_left_over("chy_test_8000_7_0", 9000));
        assert!(!is_left_over("chy_test_mine", 9000));
        assert!(!is_left_over("app", 9000));
    }
}
