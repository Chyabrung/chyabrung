//! `chy cache:clear` and `chy cache:prune`.

use crate::util::{ok, CliResult};
use chyabrung_db::{Cache, CacheStore, Db};
use futures_util::future::BoxFuture;

type Op = fn(CacheStore) -> BoxFuture<'static, chyabrung_core::Result<()>>;

/// Remove every value from a cache store (default: `CACHE_STORE`).
pub fn clear(store: Option<&str>) -> CliResult {
    run(store, "restarting the app empties it", |s| Box::pin(async move { s.flush().await }), "cleared")
}

/// Remove expired values from a cache store (default: `CACHE_STORE`).
pub fn prune(store: Option<&str>) -> CliResult {
    run(store, "it drops expired values on its own", |s| Box::pin(async move { s.prune().await }), "removed expired values from")
}

fn run(store: Option<&str>, memory_note: &str, op: Op, done: &str) -> CliResult {
    chyabrung_core::config::load_dotenv();
    let name = match store {
        Some(s) => s.to_string(),
        None => chyabrung_core::config::env_value("CACHE_STORE").unwrap_or_else(|| "memory".into()),
    };
    if name == "memory" {
        ok(&format!("the memory cache lives inside the running app: {memory_note}"));
        return Ok(());
    }
    crate::db::runtime()?.block_on(async {
        let own_connection = chyabrung_core::config::env_value("DB_CACHE_CONNECTION").is_some();
        if matches!(name.as_str(), "database" | "failover") && !own_connection {
            let connected = Db::try_connect_env().await;
            if name == "database" {
                connected.map_err(|e| e.message().to_string())?;
            }
        }
        let store = Cache::store(&name).map_err(|e| e.message().to_string())?;
        op(store).await.map_err(|e| e.message().to_string())?;
        ok(&format!("{done} the {name} cache"));
        Ok(())
    })
}
