//! Carries [live updates](chyabrung_core::live) between servers, over Redis
//! or PostgreSQL. `LIVE_CONNECTION` in `.env` turns it on.

use chyabrung_core::{live, Error, Result};
use serde::{Deserialize, Serialize};
use std::future::Future;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::mpsc::{self, error::TrySendError, Receiver};
use tokio::task::JoinHandle;

/// Every server says something this often, so a dead connection is noticed.
const HEARTBEAT: Duration = Duration::from_secs(25);
/// Longer silence means that the connection is dead.
const SILENCE: Duration = Duration::from_secs(80);
/// Events kept while the connection is down.
const WAITING: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    #[cfg(feature = "redis")]
    Redis,
    #[cfg(feature = "postgres")]
    Postgres,
}

/// What travels between servers. A heartbeat has no name.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Message {
    from: String,
    name: String,
    event: String,
}

fn kind_of(setting: &str) -> std::result::Result<Kind, String> {
    match setting.to_ascii_lowercase().as_str() {
        #[cfg(feature = "redis")]
        "redis" => Ok(Kind::Redis),
        #[cfg(not(feature = "redis"))]
        "redis" => Err("LIVE_CONNECTION=redis needs the redis feature: run `chy add redis`".into()),
        #[cfg(feature = "postgres")]
        "pgsql" | "postgres" | "postgresql" => Ok(Kind::Postgres),
        #[cfg(not(feature = "postgres"))]
        "pgsql" | "postgres" | "postgresql" => Err("LIVE_CONNECTION=pgsql needs the postgres feature: run `chy add postgres`".into()),
        other => Err(format!("LIVE_CONNECTION is `{other}`, but it can be `redis` or `pgsql`")),
    }
}

/// Connect to the other servers, if `LIVE_CONNECTION` says how and it did not
/// happen yet. Called by every function of `live`.
#[doc(hidden)]
pub fn connect() {
    static KIND: OnceLock<Option<Kind>> = OnceLock::new();
    static TASK: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);

    // Tests must not reach the servers in `.env`.
    if chyabrung_core::test_run::TestRun::current().is_some() {
        return;
    }
    let kind = KIND.get_or_init(|| {
        chyabrung_core::config::load_dotenv();
        let setting = chyabrung_core::config::env_value("LIVE_CONNECTION")?;
        kind_of(&setting).map_err(|e| tracing::error!("live updates reach only this server: {e}")).ok()
    });
    let Some(kind) = *kind else { return };
    let mut task = TASK.lock().unwrap_or_else(|e| e.into_inner());
    if task.as_ref().is_some_and(|t| !t.is_finished()) {
        return;
    }
    let Ok(runtime) = tokio::runtime::Handle::try_current() else { return };
    let me = crate::cache::random_token();
    let (tx, rx) = mpsc::channel(WAITING);
    let from = me.clone();
    live::set_relay(move |name, event| {
        let message = Message { from: from.clone(), name: name.into(), event: event.into() };
        if let Err(TrySendError::Full(_)) = tx.try_send(message) {
            tracing::warn!("a live update for `{name}` was not sent to the other servers: too many are waiting");
        }
    });
    *task = Some(runtime.spawn(run(kind, me, rx)));
}

/// Stay connected for as long as the app runs.
async fn run(kind: Kind, me: String, rx: Receiver<Message>) {
    let mut outbox = Outbox { me: me.clone(), rx, unsent: None };
    let mut wait = Duration::from_secs(1);
    loop {
        let started = tokio::time::Instant::now();
        let end = match kind {
            #[cfg(feature = "redis")]
            Kind::Redis => over_redis(&me, &mut outbox).await,
            #[cfg(feature = "postgres")]
            Kind::Postgres => over_postgres(&me, &mut outbox).await,
        };
        if started.elapsed() > SILENCE {
            wait = Duration::from_secs(1);
        }
        if let Err(e) = end {
            tracing::error!("live updates reach only this server: {}. Trying again in {}s", e.message(), wait.as_secs());
        }
        tokio::time::sleep(wait).await;
        wait = (wait * 2).min(Duration::from_secs(30));
    }
}

/// Events on their way to the other servers.
struct Outbox {
    me: String,
    rx: Receiver<Message>,
    /// The one that failed, sent first on the next connection.
    unsent: Option<String>,
}

impl Outbox {
    /// Send what comes with `publish`, until that fails.
    async fn send<F, Fut>(&mut self, publish: F) -> Result<()>
    where
        F: Fn(String) -> Fut,
        Fut: Future<Output = Result<()>>,
    {
        loop {
            let text = match self.unsent.take() {
                Some(text) => text,
                None => {
                    let message = match tokio::time::timeout(HEARTBEAT, self.rx.recv()).await {
                        Ok(Some(message)) => message,
                        Ok(None) => std::future::pending().await,
                        Err(_) => Message { from: self.me.clone(), name: String::new(), event: String::new() },
                    };
                    serde_json::to_string(&message)?
                }
            };
            if let Err(e) = publish(text.clone()).await {
                self.unsent = Some(text);
                return Err(e);
            }
        }
    }
}

/// Show an event of another server. Our own were shown when they were sent.
fn receive(me: &str, text: &str) {
    match serde_json::from_str::<Message>(text) {
        Ok(m) if m.from != me && !m.name.is_empty() => live::receive(&m.name, m.event),
        Ok(_) => {}
        Err(e) => tracing::warn!("a live update from another server cannot be read: {e}"),
    }
}

fn lost() -> Error {
    Error::unavailable("the connection was lost")
}

#[cfg(feature = "redis")]
async fn over_redis(me: &str, outbox: &mut Outbox) -> Result<()> {
    use chyabrung_core::reexports::futures_util::StreamExt;

    let fail = |e: redis::RedisError| Error::unavailable(format!("Redis failed: {e}")).with_source(e);
    let channel = format!("{}live", crate::cache::prefix());
    let client = redis::Client::open(crate::cache::redis::redis_url()).map_err(fail)?;
    let mut inbox = client.get_async_pubsub().await.map_err(fail)?;
    inbox.subscribe(&channel).await.map_err(fail)?;
    let out = client.get_multiplexed_async_connection().await.map_err(fail)?;
    live::refresh_all();

    let listen = async {
        let mut messages = inbox.on_message();
        loop {
            let message = tokio::time::timeout(SILENCE, messages.next()).await.ok().flatten().ok_or_else(lost)?;
            receive(me, &message.get_payload::<String>().map_err(fail)?);
        }
    };
    let send = outbox.send(|text| {
        let (mut out, channel) = (out.clone(), channel.as_str());
        async move { redis::cmd("PUBLISH").arg(channel).arg(text).query_async::<()>(&mut out).await.map_err(fail) }
    });
    tokio::select! {
        end = listen => end,
        end = send => end,
    }
}

#[cfg(feature = "postgres")]
const CHANNEL: &str = "chy_live";
/// PostgreSQL refuses notifications of 8000 bytes and more.
#[cfg(feature = "postgres")]
const PART: usize = 7000;

#[cfg(feature = "postgres")]
async fn over_postgres(me: &str, outbox: &mut Outbox) -> Result<()> {
    use sqlx::postgres::{PgListener, PgPoolOptions};

    let url = chyabrung_core::config::database_url().map_err(Error::internal)?;
    if crate::Dialect::from_url(&url) != Some(crate::Dialect::Postgres) {
        return Err(Error::internal("LIVE_CONNECTION=pgsql uses the app's database, but that is not PostgreSQL; use LIVE_CONNECTION=redis"));
    }
    let fail = |e: sqlx::Error| Error::unavailable(format!("PostgreSQL failed: {e}")).with_source(e);
    // One connection to listen, one to send.
    let pool = PgPoolOptions::new().max_connections(2).connect(&url).await.map_err(fail)?;
    let mut inbox = PgListener::connect_with(&pool).await.map_err(fail)?;
    inbox.listen(CHANNEL).await.map_err(fail)?;
    live::refresh_all();

    let listen = async {
        let mut parts = Parts::default();
        loop {
            let next = tokio::time::timeout(SILENCE, inbox.try_recv()).await.map_err(|_| lost())?;
            let part = next.map_err(fail)?.ok_or_else(lost)?;
            if let Some(text) = parts.add(part.payload()) {
                receive(me, &text);
            }
        }
    };
    let send = outbox.send(|text| {
        let pool = &pool;
        async move {
            let sql = "SELECT pg_notify($1, part) FROM unnest($2::text[]) AS part";
            sqlx::query(sql).bind(CHANNEL).bind(split(&text)).execute(pool).await.map(|_| ()).map_err(fail)
        }
    });
    tokio::select! {
        end = listen => end,
        end = send => end,
    }
}

/// Cut a text into notifications: `<id> <number> <last?> <text>`.
#[cfg(feature = "postgres")]
fn split(text: &str) -> Vec<String> {
    let id = crate::cache::random_token();
    let mut out = Vec::new();
    let mut rest = text;
    loop {
        let mut end = rest.len().min(PART);
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        let last = end == rest.len();
        out.push(format!("{id} {} {} {}", out.len(), u8::from(last), &rest[..end]));
        rest = &rest[end..];
        if last {
            return out;
        }
    }
}

/// Puts a text back together. The parts of one text arrive in order, with
/// nothing in between, because one statement sent them.
#[cfg(feature = "postgres")]
#[derive(Default)]
struct Parts {
    id: String,
    next: usize,
    text: String,
}

#[cfg(feature = "postgres")]
impl Parts {
    fn add(&mut self, part: &str) -> Option<String> {
        let mut words = part.splitn(4, ' ');
        let (id, number, last, text) = (words.next()?, words.next()?.parse::<usize>().ok()?, words.next()?, words.next()?);
        if number == 0 {
            *self = Self { id: id.into(), ..Self::default() };
        }
        if id != self.id || number != self.next {
            return None;
        }
        self.next += 1;
        self.text.push_str(text);
        (last == "1").then(|| std::mem::take(&mut self.text))
    }
}

#[cfg(all(test, feature = "postgres"))]
mod tests {
    use super::*;

    #[test]
    fn long_texts_are_cut_and_joined() {
        let long = "ड".repeat(PART);
        for text in ["", "short with spaces", long.as_str()] {
            let parts = split(text);
            assert!(parts.iter().all(|p| p.len() < 8000));
            let mut join = Parts::default();
            let done: Vec<String> = parts.iter().filter_map(|p| join.add(p)).collect();
            assert_eq!(done, [text]);
        }
        let mut join = Parts::default();
        assert_eq!(join.add(&split(&long)[1]), None, "the start was missed");
        assert_eq!(join.add("nonsense"), None);
    }

    #[test]
    fn unknown_connections_are_explained() {
        assert_eq!(kind_of("PGSQL").unwrap(), Kind::Postgres);
        assert!(kind_of("mysql").unwrap_err().contains("`redis` or `pgsql`"));
    }
}
