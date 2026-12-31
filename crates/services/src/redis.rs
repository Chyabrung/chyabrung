//! Messages over Redis. Events are kept in streams, questions in lists.

use crate::inbox::Inbox;
use crate::message::{Message, Reply};
use crate::transport::{refuse_wildcards, Connects, Transport, Waiting};
use crate::url::failed;
use chyabrung_core::{Error, Result};
use futures_util::StreamExt;
use redis::aio::{ConnectionManager, ConnectionManagerConfig, MultiplexedConnection};
use redis::streams::{StreamAutoClaimReply, StreamId, StreamReadReply};
use redis::{AsyncCommands, Client};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::collections::BTreeMap;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, OnceCell};

/// How many events a stream keeps for services that are not running.
const KEPT: usize = 100_000;
/// After this time without a sign of life, another copy takes over an event.
const LOST: Duration = Duration::from_secs(120);
/// A connection that says nothing for this long, when it should, is broken.
const SILENT: Duration = Duration::from_secs(10);

/// Wait for the answer of a command that itself waits for a second at most.
async fn soon<T>(answer: impl Future<Output = redis::RedisResult<T>>) -> Result<T> {
    match tokio::time::timeout(SILENT, answer).await {
        Ok(answer) => answer.map_err(error),
        Err(_) => Err(Error::unavailable("Redis does not answer any more")),
    }
}

fn event_key(name: &str) -> String {
    format!("chy:event:{}", name.replace('/', "."))
}

fn question_key(name: &str) -> String {
    format!("chy:ask:{}", name.replace('/', "."))
}

fn error(e: redis::RedisError) -> Error {
    failed("Redis", e)
}

/// A question, as it is written to its list.
#[derive(Serialize, Deserialize)]
struct Question {
    id: String,
    answer_to: String,
    headers: BTreeMap<String, String>,
    data: Box<RawValue>,
}

/// An answer, as it is published to `answer_to`.
#[derive(Serialize, Deserialize)]
struct Answer {
    id: String,
    status: u16,
    data: Box<RawValue>,
}

fn raw(data: &[u8]) -> Result<Box<RawValue>> {
    serde_json::from_slice(data).map_err(|e| Error::internal(format!("a message must be JSON: {e}")))
}

pub(crate) struct Redis {
    client: Client,
    commands: OnceCell<ConnectionManager>,
    /// The channel on which this app gets its answers.
    answers: String,
    waiting: Waiting,
    receiving: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl Drop for Redis {
    fn drop(&mut self) {
        if let Some(task) = self.receiving.get_mut() {
            task.abort();
        }
    }
}

impl Redis {
    pub(crate) fn new(url: &str) -> Result<Self> {
        let client = Client::open(url).map_err(|e| Error::internal(format!("the Redis address can't be used: {e}")))?;
        Ok(Self {
            client,
            commands: OnceCell::new(),
            answers: format!("chy:answer:{}", uuid::Uuid::new_v4()),
            waiting: Waiting::default(),
            receiving: Mutex::new(None),
        })
    }

    async fn commands(&self) -> Result<ConnectionManager> {
        let connect = || async {
            let config = ConnectionManagerConfig::new().set_number_of_retries(2).set_connection_timeout(Duration::from_secs(5)).set_response_timeout(SILENT);
            self.client.get_connection_manager_with_config(config).await.map_err(|e| failed("can't connect to Redis", e))
        };
        self.commands.get_or_try_init(connect).await.cloned()
    }

    /// A connection of its own, for commands that wait.
    async fn blocking(&self) -> Result<MultiplexedConnection> {
        let connect = self.client.get_multiplexed_async_connection();
        match tokio::time::timeout(Duration::from_secs(5), connect).await {
            Ok(connected) => connected.map_err(|e| failed("can't connect to Redis", e)),
            Err(_) => Err(Error::unavailable("Redis did not answer in 5 seconds")),
        }
    }

    /// Make sure that answers arrive.
    async fn receive_answers(&self) -> Result<()> {
        let mut receiving = self.receiving.lock().await;
        if receiving.as_ref().is_some_and(|task| !task.is_finished()) {
            return Ok(());
        }
        let connected = async {
            let mut answers = self.client.get_async_pubsub().await?;
            answers.subscribe(&self.answers).await?;
            Ok(answers)
        };
        let answers = match tokio::time::timeout(Duration::from_secs(5), connected).await {
            Ok(answers) => answers.map_err(|e: redis::RedisError| failed("can't connect to Redis", e))?,
            Err(_) => return Err(Error::unavailable("Redis did not answer in 5 seconds")),
        };
        let (waiting, channel) = (self.waiting.clone(), self.answers.clone());
        let mut commands = self.commands().await?;
        *receiving = Some(tokio::spawn(async move {
            let mut answers = answers.into_on_message();
            let mut checking = false;
            loop {
                let message = match tokio::time::timeout(SILENT, answers.next()).await {
                    Ok(Some(message)) => message,
                    Ok(None) => break,
                    Err(_) if checking => {
                        tracing::warn!("the connection for answers from Redis was lost");
                        break;
                    }
                    // Quiet, or cut off without a word? An empty message tells.
                    Err(_) => {
                        checking = commands.publish::<_, _, ()>(&channel, "").await.is_ok();
                        continue;
                    }
                };
                checking = false;
                if message.get_payload_bytes().is_empty() {
                    continue;
                }
                match serde_json::from_slice::<Answer>(message.get_payload_bytes()) {
                    Ok(a) => waiting.resolve(&a.id, Reply { status: a.status, data: a.data.get().to_string().into() }),
                    Err(e) => tracing::warn!("got an answer that can't be read: {e}"),
                }
            }
            waiting.clear();
        }));
        Ok(())
    }

    async fn questions(&self, inbox: &Inbox) -> Result<()> {
        if inbox.questions().is_empty() {
            return Ok(());
        }
        let keys: Vec<String> = inbox.questions().iter().map(|n| question_key(n)).collect();
        let mut waits = self.blocking().await?;
        let commands = self.commands().await?;
        while !inbox.is_stopped() {
            inbox.ready_for_questions().await;
            let next: Option<(String, Vec<u8>)> = soon(waits.blpop(&keys, 1.0)).await?;
            let Some((key, text)) = next else { continue };
            let name = keys.iter().position(|k| *k == key).map_or(key.as_str(), |i| inbox.questions()[i].as_str());
            let question: Question = match serde_json::from_slice(&text) {
                Ok(question) => question,
                Err(e) => {
                    tracing::error!("a question for `{name}` can't be read: {e}");
                    continue;
                }
            };
            let mut message = Message::received(name, question.data.get().to_string());
            message.headers = question.headers;
            let (to, mut commands) = (inbox.clone(), commands.clone());
            inbox.spawn(async move {
                let reply = to.answer(message).await;
                let sent = async {
                    let answer = Answer { id: question.id, status: reply.status, data: raw(&reply.data)? };
                    let text = serde_json::to_vec(&answer)?;
                    commands.publish::<_, _, ()>(question.answer_to, text).await.map_err(error)
                };
                if let Err(e) = sent.await {
                    tracing::error!("an answer could not be sent: {}", e.message());
                }
            });
        }
        Ok(())
    }

    async fn events(&self, inbox: &Inbox) -> Result<()> {
        if inbox.events().is_empty() {
            return Ok(());
        }
        let group = inbox.service();
        let me = uuid::Uuid::new_v4().to_string();
        let names: Arc<Vec<(String, String)>> = Arc::new(inbox.events().iter().map(|n| (event_key(n), n.clone())).collect());
        let mut commands = self.commands().await?;
        for (key, _) in names.iter() {
            let made: redis::RedisResult<()> = commands.xgroup_create_mkstream(key, group, "$").await;
            match made {
                Err(e) if e.code() != Some("BUSYGROUP") => return Err(error(e)),
                _ => {}
            }
        }
        let mut waits = self.blocking().await?;
        let mut look_for_lost = tokio::time::interval(LOST / 4);
        while !inbox.is_stopped() {
            tokio::select! {
                biased;
                _ = look_for_lost.tick() => {
                    for (key, name) in names.iter() {
                        let lost: StreamAutoClaimReply = redis::cmd("XAUTOCLAIM")
                            .arg(key).arg(group).arg(&me).arg(LOST.as_millis() as u64).arg("0-0").arg("COUNT").arg(100)
                            .query_async(&mut commands).await.map_err(error)?;
                        for entry in lost.claimed {
                            handle(inbox, &commands, key, name, &me, entry);
                        }
                    }
                    continue;
                }
                () = inbox.ready_for_events() => {}
            }
            let mut next = redis::cmd("XREADGROUP");
            next.arg("GROUP").arg(group).arg(&me).arg("COUNT").arg(10).arg("BLOCK").arg(1000).arg("STREAMS")
                .arg(names.iter().map(|(key, _)| key).collect::<Vec<_>>())
                .arg(vec![">"; names.len()]);
            let read: Option<StreamReadReply> = soon(next.query_async(&mut waits)).await?;
            for stream in read.into_iter().flat_map(|r| r.keys) {
                let Some((key, name)) = names.iter().find(|(key, _)| *key == stream.key) else { continue };
                for entry in stream.ids {
                    handle(inbox, &commands, key, name, &me, entry);
                }
            }
        }
        inbox.finish().await;
        // Leave no trace, unless an event is still open for another copy.
        for (key, _) in names.iter() {
            let open: redis::RedisResult<Vec<redis::Value>> =
                redis::cmd("XPENDING").arg(key).arg(group).arg("-").arg("+").arg(1).arg(&me).query_async(&mut commands).await;
            if open.is_ok_and(|open| open.is_empty()) {
                let _: redis::RedisResult<()> = commands.xgroup_delconsumer(key, group, &me).await;
            }
        }
        Ok(())
    }
}

/// Handle one event and confirm it. Until then it stays marked as ours.
fn handle(inbox: &Inbox, commands: &ConnectionManager, key: &str, name: &str, me: &str, entry: StreamId) {
    let mut message = Message::received(name, entry.get::<Vec<u8>>("data").unwrap_or_default());
    if let Some(headers) = entry.get::<String>("headers") {
        message.headers = serde_json::from_str(&headers).unwrap_or_default();
    }
    let (to, mut commands) = (inbox.clone(), commands.clone());
    let (key, me, id) = (key.to_string(), me.to_string(), entry.id);
    inbox.spawn(async move {
        let mut alive = commands.clone();
        let stay = async {
            loop {
                tokio::time::sleep(LOST / 4).await;
                let _: redis::RedisResult<redis::Value> = redis::cmd("XCLAIM")
                    .arg(&key).arg(to.service()).arg(&me).arg(0).arg(&id).arg("JUSTID").query_async(&mut alive).await;
            }
        };
        let done = tokio::select! {
            done = to.event(message) => done,
            () = stay => false,
        };
        if done {
            let confirmed: redis::RedisResult<()> = commands.xack(&key, to.service(), &[&id]).await;
            if let Err(e) = confirmed {
                tracing::warn!("an event of `{key}` was handled but could not be confirmed, so it will arrive again: {e}");
            }
        }
    });
}

#[async_trait::async_trait]
impl Connects for Redis {
    async fn connect(&self, _name: &str, question: bool) -> Result<()> {
        if question {
            self.receive_answers().await?;
        }
        self.commands().await.map(|_| ())
    }
}

#[async_trait::async_trait]
impl Transport for Redis {
    async fn emit(&self, message: Message) -> Result<()> {
        let mut commands = self.commands().await?;
        redis::cmd("XADD")
            .arg(event_key(&message.name)).arg("MAXLEN").arg("~").arg(KEPT).arg("*")
            .arg("data").arg(&message.data[..])
            .arg("headers").arg(serde_json::to_string(&message.headers)?)
            .query_async::<()>(&mut commands).await.map_err(error)
    }

    async fn ask(&self, message: Message) -> Result<Reply> {
        self.receive_answers().await?;
        let id = uuid::Uuid::new_v4().to_string();
        let answer = self.waiting.add(&id);
        let key = question_key(&message.name);
        let question = Question { id, answer_to: self.answers.clone(), data: raw(&message.data)?, headers: message.headers };
        let mut commands = self.commands().await?;
        // A list that nobody reads disappears.
        redis::pipe()
            .rpush(&key, serde_json::to_vec(&question)?).ignore()
            .expire(&key, 600).ignore()
            .query_async::<()>(&mut commands).await.map_err(error)?;
        answer.wait().await
    }

    async fn listen(&self, inbox: Inbox) -> Result<()> {
        tokio::try_join!(self.questions(&inbox), self.events(&inbox))?;
        inbox.finish().await;
        Ok(())
    }

    fn check(&self, inbox: &Inbox) -> Result<()> {
        refuse_wildcards(inbox, "Redis")
    }
}
