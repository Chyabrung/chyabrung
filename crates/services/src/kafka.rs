//! Messages over Kafka. Each name is a topic, each service a consumer group.

use crate::inbox::Inbox;
use crate::message::{Message, Reply, KEY};
use crate::transport::{lock, refuse_wildcards, Connects, Transport, Waiting};
use crate::url::{failed, Url};
use chyabrung_core::{Error, Result};
use krafka::admin::{
    AlterConsumerGroupOffsetsOptions, CreateTopicsOptions, DescribeTopicsOptions, ListConsumerGroupOffsetsOptions, ListOffsetsOptions, NewTopic, OffsetSpec,
};
use krafka::auth::{AuthConfig, TlsConfig};
use krafka::consumer::{AutoOffsetReset, Consumer, ConsumerRecord, OffsetTracker, TopicPartition};
use krafka::error::ErrorCode;
use krafka::producer::Producer;
use krafka::{KrafkaError, Record};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use tokio::sync::{mpsc, Mutex, OnceCell};

/// The topic for answers. Every app that asks reads it and keeps its own.
const ANSWERS: &str = "chy.answers";
const ANSWER_TO: &str = "answer-to";
const QUESTION: &str = "question-id";
const STATUS: &str = "status";
/// How many events of one partition wait in memory.
const QUEUED: usize = 100;

fn error(e: KrafkaError) -> Error {
    failed("Kafka", e)
}

fn topic(name: &str) -> String {
    name.replace('/', ".")
}

fn read(name: String, record: &ConsumerRecord) -> Message {
    let mut message = Message::received(name, record.value.clone().unwrap_or_default());
    for (key, value) in &record.headers {
        if let Some(value) = value.and_then(|v| std::str::from_utf8(v).ok()) {
            message.headers.insert(key.to_ascii_lowercase(), value.to_string());
        }
    }
    message
}

pub(crate) struct Kafka {
    hosts: String,
    auth: Option<AuthConfig>,
    sender: OnceCell<Sender>,
    topics: StdMutex<HashSet<String>>,
    waiting: Waiting,
    receiving: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

struct Sender {
    kafka: krafka::Kafka,
    producer: Arc<Producer>,
}

impl Drop for Kafka {
    fn drop(&mut self) {
        if let Some(task) = self.receiving.get_mut() {
            task.abort();
        }
    }
}

impl Kafka {
    pub(crate) fn new(url: &Url) -> Result<Self> {
        let hosts: Vec<String> = url.hosts.split(',').map(|h| if h.contains(':') { h.to_string() } else { format!("{h}:9092") }).collect();
        let encrypted = url.scheme == "kafka+ssl";
        let mut auth = None;
        if let Some(user) = &url.user {
            let password = url.password.clone().unwrap_or_default();
            auth = Some(match url.query("mechanism").unwrap_or("plain").to_ascii_lowercase().as_str() {
                "plain" => AuthConfig::sasl_plain(user, password),
                "scram-sha-256" => AuthConfig::sasl_scram_sha256(user, password),
                "scram-sha-512" => AuthConfig::sasl_scram_sha512(user, password),
                other => return Err(Error::internal(format!("Kafka login `{other}` is not known: use plain, scram-sha-256 or scram-sha-512"))),
            });
        }
        if encrypted {
            auth = Some(auth.map_or_else(|| AuthConfig::ssl(TlsConfig::new()), |a| a.with_tls(TlsConfig::new())));
        }
        Ok(Self {
            hosts: hosts.join(","),
            auth,
            sender: OnceCell::new(),
            topics: StdMutex::default(),
            waiting: Waiting::default(),
            receiving: Mutex::new(None),
        })
    }

    async fn sender(&self) -> Result<&Sender> {
        self.sender
            .get_or_try_init(|| async {
                crate::url::tls();
                let mut kafka = krafka::Kafka::builder(&self.hosts).client_id("chyabrung").connect_timeout(Duration::from_secs(5));
                if let Some(auth) = &self.auth {
                    kafka = kafka.security(auth.clone());
                }
                let kafka = kafka.connect().await.map_err(|e| failed("can't connect to Kafka", e))?;
                let producer = Arc::new(kafka.producer().build().await.map_err(error)?);
                Ok(Sender { kafka, producer })
            })
            .await
    }

    /// Create the topics that do not exist yet.
    async fn topics(&self, names: &[String]) -> Result<&Sender> {
        let sender = self.sender().await?;
        let new: Vec<String> = {
            let known = lock(&self.topics);
            names.iter().filter(|n| !known.contains(*n)).cloned().collect()
        };
        if new.is_empty() {
            return Ok(sender);
        }
        let admin = sender.kafka.admin();
        let known = admin.describe_topics(&new, DescribeTopicsOptions::default()).await.map_err(error)?;
        let missing: Vec<NewTopic> = new
            .iter()
            .filter(|n| !matches!(known.get(*n), Some(Ok(_))))
            .map(|n| NewTopic::new(n.as_str(), -1, -1))
            .collect::<krafka::Result<_>>()
            .map_err(error)?;
        if !missing.is_empty() {
            for (name, made) in admin.create_topics(missing, CreateTopicsOptions::default()).await.map_err(error)? {
                match made {
                    Err(e) if e.broker_code() != Some(ErrorCode::TopicAlreadyExists) => return Err(failed(&format!("the Kafka topic `{name}` could not be made"), e)),
                    _ => {}
                }
            }
            // A new topic needs a moment until every server knows it.
            for _ in 0..50 {
                let all = admin.describe_topics(&new, DescribeTopicsOptions::default()).await.map_err(error)?;
                if new.iter().all(|n| matches!(all.get(n), Some(Ok(t)) if !t.partitions.is_empty())) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
        lock(&self.topics).extend(new);
        Ok(sender)
    }

    async fn partitions(&self, sender: &Sender, topics: &[String]) -> Result<Vec<TopicPartition>> {
        let all = sender.kafka.admin().describe_topics(topics, DescribeTopicsOptions::default()).await.map_err(error)?;
        let mut partitions = Vec::new();
        for (name, topic) in all {
            for partition in topic.map_err(error)?.partitions {
                partitions.push(TopicPartition::new(name.clone(), partition.partition));
            }
        }
        Ok(partitions)
    }

    /// Make sure that answers arrive.
    async fn receive_answers(&self) -> Result<()> {
        let mut receiving = self.receiving.lock().await;
        if receiving.as_ref().is_some_and(|task| !task.is_finished()) {
            return Ok(());
        }
        let topics = [ANSWERS.to_string()];
        let sender = self.topics(&topics).await?;
        let partitions = self.partitions(sender, &topics).await?;
        let ends = sender
            .kafka
            .admin()
            .list_offsets(partitions.iter().map(|p| (p.clone(), OffsetSpec::Latest)), ListOffsetsOptions::default())
            .await
            .map_err(error)?;
        let consumer = sender.kafka.consumer_without_group().auto_offset_reset(AutoOffsetReset::Latest).build().await.map_err(error)?;
        consumer.assign(ANSWERS, partitions.iter().map(|p| p.partition).collect()).await.map_err(error)?;
        for (at, end) in ends {
            consumer.seek(&at.topic, at.partition, end.map_err(error)?.offset).await.map_err(error)?;
        }
        let waiting = self.waiting.clone();
        *receiving = Some(tokio::spawn(async move {
            loop {
                match consumer.recv().await {
                    Ok(Some(record)) => {
                        let Some(id) = record.headers.get_str(QUESTION) else { continue };
                        let status = record.headers.get_str(STATUS).and_then(|s| s.parse().ok()).unwrap_or(200);
                        waiting.resolve(id, Reply { status, data: record.value.clone().unwrap_or_default() });
                    }
                    Ok(None) => break,
                    Err(e) => {
                        tracing::warn!("answers can't be read from Kafka: {e}");
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                }
            }
            waiting.clear();
        }));
        Ok(())
    }

    /// A service gets the events from its first start on, also those sent
    /// while it does not run.
    async fn start_from_now(&self, sender: &Sender, group: &str, topics: &[String]) -> Result<()> {
        let admin = sender.kafka.admin();
        let partitions = self.partitions(sender, topics).await?;
        let known = admin.list_consumer_group_offsets(group, ListConsumerGroupOffsetsOptions::default()).await.map_err(error)?;
        let new: Vec<TopicPartition> =
            partitions.into_iter().filter(|p| !matches!(known.get(p), Some(Ok(o)) if o.offset.is_some())).collect();
        if new.is_empty() {
            return Ok(());
        }
        let ends = admin.list_offsets(new.into_iter().map(|p| (p, OffsetSpec::Latest)), ListOffsetsOptions::default()).await.map_err(error)?;
        let mut starts = Vec::new();
        for (partition, end) in ends {
            starts.push((partition, end.map_err(error)?.offset));
        }
        // While another copy runs, it has set them already.
        match admin.alter_consumer_group_offsets(group, starts, AlterConsumerGroupOffsetsOptions::default()).await {
            Ok(set) => {
                for (partition, result) in set {
                    if let Err(e) = result {
                        tracing::debug!("the start of {partition:?} was not set: {e}");
                    }
                }
            }
            Err(e) => tracing::debug!("the start of the events was not set: {e}"),
        }
        Ok(())
    }

    async fn send(&self, sender: &Sender, mut message: Message, topic: String) -> Result<()> {
        let mut record = Record::new(topic, message.data);
        if let Some(key) = message.headers.remove(KEY) {
            record = record.key(key);
        }
        for (key, value) in message.headers {
            record = record.header(key, value);
        }
        sender.producer.send(record).await.map(|_| ()).map_err(|e| failed(&format!("`{}` could not be sent", message.name), e))
    }
}

/// Events of one partition, handled one after another.
struct Lane {
    records: mpsc::UnboundedSender<ConsumerRecord>,
    waiting: Arc<std::sync::atomic::AtomicUsize>,
    paused: bool,
}

struct Lanes<'a> {
    inbox: &'a Inbox,
    tracker: OffsetTracker,
    names: HashMap<String, String>,
    lanes: HashMap<(Arc<str>, i32), Lane>,
}

impl Lanes<'_> {
    fn push(&mut self, record: ConsumerRecord) {
        let at = (record.topic.clone(), record.partition);
        let lane = self.lanes.entry(at).or_insert_with(|| {
            let (records, mut next) = mpsc::unbounded_channel::<ConsumerRecord>();
            let waiting = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let (inbox, tracker, left) = (self.inbox.clone(), self.tracker.clone(), waiting.clone());
            let name = self.names.get(&*record.topic).cloned().unwrap_or_else(|| record.topic.to_string());
            self.inbox.spawn(async move {
                while let Some(record) = next.recv().await {
                    if inbox.is_stopped() {
                        break;
                    }
                    let open = tracker.track(&record);
                    if !inbox.event(read(name.clone(), &record)).await {
                        break;
                    }
                    open.done();
                    left.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                }
            });
            Lane { records, waiting, paused: false }
        });
        lane.waiting.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let _ = lane.records.send(record);
    }

    /// Stop reading a partition whose events pile up.
    async fn balance(&mut self, consumer: &Consumer) {
        for ((topic, partition), lane) in &mut self.lanes {
            let waiting = lane.waiting.load(std::sync::atomic::Ordering::SeqCst);
            if !lane.paused && waiting >= QUEUED {
                lane.paused = true;
                consumer.pause(topic, &[*partition]).await;
            } else if lane.paused && waiting < QUEUED / 2 {
                lane.paused = false;
                consumer.resume(topic, &[*partition]).await;
            }
        }
    }
}

#[async_trait::async_trait]
impl Connects for Kafka {
    async fn connect(&self, name: &str, question: bool) -> Result<()> {
        self.topics(&[topic(name)]).await?;
        if question {
            self.receive_answers().await?;
        }
        Ok(())
    }
}

#[async_trait::async_trait]
impl Transport for Kafka {
    async fn emit(&self, message: Message) -> Result<()> {
        let topic = topic(&message.name);
        let sender = self.topics(std::slice::from_ref(&topic)).await?;
        self.send(sender, message, topic).await
    }

    async fn ask(&self, mut message: Message) -> Result<Reply> {
        let topic = topic(&message.name);
        let sender = self.topics(std::slice::from_ref(&topic)).await?;
        self.receive_answers().await?;
        let id = uuid::Uuid::new_v4().to_string();
        let answer = self.waiting.add(&id);
        message.headers.insert(QUESTION.into(), id);
        message.headers.insert(ANSWER_TO.into(), ANSWERS.into());
        self.send(sender, message, topic).await?;
        answer.wait().await
    }

    async fn listen(&self, inbox: Inbox) -> Result<()> {
        let names: HashMap<String, String> = inbox.questions().iter().chain(inbox.events()).map(|n| (topic(n), n.clone())).collect();
        let topics: Vec<String> = names.keys().cloned().collect();
        let sender = self.topics(&topics).await?;
        self.start_from_now(sender, inbox.service(), &topics).await?;
        let consumer = sender
            .kafka
            .consumer(inbox.service())
            .auto_offset_reset(AutoOffsetReset::Earliest)
            .enable_auto_commit(false)
            .build()
            .await
            .map_err(error)?;
        consumer.subscribe(&topics).await.map_err(error)?;
        let tracker = OffsetTracker::new(&consumer).map_err(error)?;
        let questions: HashSet<String> = inbox.questions().iter().map(|n| topic(n)).collect();
        let mut lanes = Lanes { inbox: &inbox, tracker: tracker.clone(), names, lanes: HashMap::new() };
        let mut commit = tokio::time::interval(Duration::from_secs(1));
        let result = loop {
            tokio::select! {
                () = inbox.stopped() => break Ok(()),
                _ = commit.tick() => {
                    if let Err(e) = tracker.commit().await {
                        tracing::warn!("Kafka did not save which events are done: {e}");
                    }
                    lanes.balance(&consumer).await;
                }
                record = consumer.recv() => match record {
                    Ok(Some(record)) if questions.contains(&*record.topic) => {
                        let open = tracker.track(&record);
                        let message = read(lanes.names[&*record.topic].clone(), &record);
                        let (to, producer) = (inbox.clone(), sender.producer.clone());
                        inbox.spawn(async move {
                            let name = message.name.clone();
                            let (back, id) = (message.header(ANSWER_TO).map(str::to_string), message.header(QUESTION).map(str::to_string));
                            let reply = to.answer(message).await;
                            if let (Some(back), Some(id)) = (back, id) {
                                let answer = Record::new(back, reply.data).header(QUESTION, id).header(STATUS, reply.status.to_string());
                                if let Err(e) = producer.send(answer).await {
                                    tracing::error!("the answer to `{name}` could not be sent: {e}");
                                }
                            }
                            open.done();
                        });
                    }
                    Ok(Some(record)) => lanes.push(record),
                    Ok(None) => break Err(Error::unavailable("Kafka closed the connection")),
                    Err(e) if e.is_retriable() => {
                        tracing::warn!("Kafka: {e}");
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                    Err(e) => break Err(error(e)),
                },
            }
        };
        drop(lanes);
        inbox.finish().await;
        let _ = tracker.commit().await;
        let _ = consumer.close().await;
        result
    }

    fn check(&self, inbox: &Inbox) -> Result<()> {
        refuse_wildcards(inbox, "Kafka")
    }
}
