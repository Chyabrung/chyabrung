//! Messages and sessions on disk, so that they are there after a restart.
//!
//! Changes are added to one file by one thread, many at a time. Whoever needs
//! to know that a change is safe waits for its number. The file is written
//! anew when most of it is old.

use crate::packet::{Filter, Properties, QoS};
use bytes::Bytes;
use chyabrung_core::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{File, OpenOptions};
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;
use tokio::sync::watch;

/// A message in the broker.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct Msg {
    pub topic: String,
    #[serde(skip)]
    pub payload: Bytes,
    pub qos: QoS,
    pub retain: bool,
    #[serde(default)]
    pub properties: Properties,
    /// When it is thrown away, in milliseconds since 1970.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<u64>,
    /// When it was sent, in milliseconds since 1970.
    pub at: u64,
}

/// A message that waits for a client, or was sent and not confirmed.
#[derive(Debug, Clone)]
pub(crate) struct Item {
    pub msg: Arc<Msg>,
    pub qos: QoS,
    pub retain: bool,
    pub ids: Vec<u32>,
    /// Its number in the store, or 0.
    pub key: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ItemInfo {
    pub key: u64,
    pub qos: QoS,
    pub retain: bool,
    pub ids: Vec<u32>,
    /// The packet id it was sent with.
    pub sent: Option<u16>,
    /// QoS 2: the client has it, the last step is missing.
    pub received: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct Saved {
    pub user: String,
    pub expiry: u32,
    /// Since when nobody is connected.
    pub away: Option<u64>,
    pub subscriptions: Vec<(Filter, Option<u32>)>,
    /// Packet ids of messages with QoS 2 that the client sent.
    pub took: BTreeSet<u16>,
    #[serde(skip)]
    pub items: BTreeMap<u64, (ItemInfo, Arc<Msg>)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) enum Change {
    /// A retained message, or none when it is empty.
    Retain(#[serde(with = "shared")] Arc<Msg>),
    Session(String, Saved),
    Gone(String),
    Queue { to: Vec<(String, ItemInfo)>, #[serde(with = "shared")] msg: Arc<Msg> },
    Sent { session: String, key: u64, id: u16, received: bool },
    Done { session: String, key: u64 },
    Took { session: String, id: u16 },
    Released { session: String, id: u16 },
}

mod shared {
    use super::{Arc, Msg};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(msg: &Arc<Msg>, to: S) -> Result<S::Ok, S::Error> {
        (**msg).serialize(to)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Arc<Msg>, D::Error> {
        Msg::deserialize(from).map(Arc::new)
    }
}

impl Change {
    fn payload(&self) -> &[u8] {
        match self {
            Self::Retain(msg) | Self::Queue { msg, .. } => &msg.payload,
            _ => &[],
        }
    }

    fn with(mut self, payload: Bytes) -> Self {
        if let Self::Retain(msg) | Self::Queue { msg, .. } = &mut self {
            Arc::make_mut(msg).payload = payload;
        }
        self
    }

    fn write(&self, to: &mut Vec<u8>) {
        let Ok(info) = serde_json::to_vec(self) else { return };
        let payload = self.payload();
        let mut sum = crc32fast::Hasher::new();
        sum.update(&info);
        sum.update(payload);
        to.extend((info.len() as u32).to_be_bytes());
        to.extend((payload.len() as u32).to_be_bytes());
        to.extend(sum.finalize().to_be_bytes());
        to.extend(info);
        to.extend(payload);
    }
}

/// Everything that was saved.
#[derive(Debug, Default)]
pub(crate) struct Image {
    pub retained: HashMap<String, Arc<Msg>>,
    pub sessions: HashMap<String, Saved>,
}

impl Image {
    fn apply(&mut self, change: Change) {
        match change {
            Change::Retain(msg) if msg.payload.is_empty() => drop(self.retained.remove(&msg.topic)),
            Change::Retain(msg) => drop(self.retained.insert(msg.topic.clone(), msg)),
            Change::Session(id, mut saved) => {
                if let Some(old) = self.sessions.remove(&id) {
                    saved.items = old.items;
                    saved.took = old.took;
                }
                self.sessions.insert(id, saved);
            }
            Change::Gone(id) => drop(self.sessions.remove(&id)),
            Change::Queue { to, msg } => {
                for (session, info) in to {
                    if let Some(session) = self.sessions.get_mut(&session) {
                        session.items.insert(info.key, (info, msg.clone()));
                    }
                }
            }
            Change::Sent { session, key, id, received } => {
                if let Some((info, _)) = self.sessions.get_mut(&session).and_then(|s| s.items.get_mut(&key)) {
                    (info.sent, info.received) = (Some(id), received);
                }
            }
            Change::Done { session, key } => {
                if let Some(session) = self.sessions.get_mut(&session) {
                    session.items.remove(&key);
                }
            }
            Change::Took { session, id } => {
                if let Some(session) = self.sessions.get_mut(&session) {
                    session.took.insert(id);
                }
            }
            Change::Released { session, id } => {
                if let Some(session) = self.sessions.get_mut(&session) {
                    session.took.remove(&id);
                }
            }
        }
    }

    /// The changes that make this from nothing.
    fn write(&self, to: &mut impl Write) -> std::io::Result<u64> {
        let (mut size, mut part) = (0, Vec::new());
        let mut put = |change: Change, last: bool| {
            change.write(&mut part);
            if part.len() > 1 << 20 || last {
                size += part.len() as u64;
                to.write_all(&part)?;
                part.clear();
            }
            Ok::<_, std::io::Error>(())
        };
        for msg in self.retained.values() {
            put(Change::Retain(msg.clone()), false)?;
        }
        for (id, session) in &self.sessions {
            put(Change::Session(id.clone(), Saved { items: BTreeMap::new(), ..session.clone() }), false)?;
            for (info, msg) in session.items.values() {
                put(Change::Queue { to: vec![(id.clone(), info.clone())], msg: msg.clone() }, false)?;
            }
        }
        // Writes what is left.
        put(Change::Gone(String::new()), true)?;
        Ok(size)
    }
}

const START: &[u8] = b"CHYMQTT1";
/// Nothing in the file is longer.
const LONGEST: u32 = 300 * 1024 * 1024;

/// Read a file up to where it ends or is broken: the last change may be cut
/// off when the computer stopped. Gives the good length.
fn read(file: &mut File) -> std::io::Result<(Image, u64, u64)> {
    let mut image = Image::default();
    let mut from = BufReader::with_capacity(1 << 20, file);
    let mut start = [0u8; 8];
    let mut good = START.len() as u64;
    let mut last_key = 0;
    if from.read_exact(&mut start).is_err() {
        return Ok((image, 0, 0));
    }
    if start != START {
        return Err(std::io::Error::other("it is not a file of this broker"));
    }
    let mut head = [0u8; 12];
    while from.read_exact(&mut head).is_ok() {
        let number = |at: usize| u32::from_be_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]);
        let (info, payload, sum) = (number(0), number(4), number(8));
        if info > LONGEST || payload > LONGEST {
            break;
        }
        let mut data = Vec::new();
        let len = u64::from(info) + u64::from(payload);
        if (&mut from).take(len).read_to_end(&mut data)? as u64 != len || crc32fast::hash(&data) != sum {
            break;
        }
        let Ok(change) = serde_json::from_slice::<Change>(&data[..info as usize]) else { break };
        if let Change::Queue { to, .. } = &change {
            last_key = to.iter().map(|(_, i)| i.key).fold(last_key, u64::max);
        }
        image.apply(change.with(Bytes::copy_from_slice(&data[info as usize..])));
        good += 12 + len;
    }
    Ok((image, good, last_key))
}

/// The open store. Cheap to clone.
#[derive(Clone)]
pub(crate) struct Store {
    changes: mpsc::Sender<(u64, Change)>,
    number: Arc<std::sync::Mutex<u64>>,
    keys: Arc<AtomicU64>,
    safe: watch::Receiver<u64>,
}

impl Store {
    /// Open the store in this folder and read what it has.
    pub(crate) fn open(folder: &Path) -> Result<(Self, Image)> {
        let path = folder.join("mqtt.store");
        let failed = |e: std::io::Error| Error::internal(format!("the MQTT store {} can't be used: {e}", path.display()));
        std::fs::create_dir_all(folder).map_err(failed)?;
        let lock = OpenOptions::new().create(true).truncate(false).write(true).open(folder.join("mqtt.lock")).map_err(failed)?;
        if lock.try_lock().is_err() {
            return Err(Error::internal(format!("another broker uses the folder {}: give each its own", folder.display())));
        }
        let mut file = OpenOptions::new().create(true).truncate(false).read(true).write(true).open(&path).map_err(failed)?;
        let (image, good, last_key) = read(&mut file).map_err(failed)?;
        if good == 0 {
            file.set_len(0).and_then(|()| file.seek(SeekFrom::Start(0))).and_then(|_| file.write_all(START)).map_err(failed)?;
        } else {
            let all = file.metadata().map_err(failed)?.len();
            if all > good {
                tracing::warn!("the MQTT store ends in a change that was not complete: {} bytes are left out", all - good);
            }
            file.set_len(good).and_then(|()| file.seek(SeekFrom::Start(good))).map_err(failed)?;
        }
        let copy = Image { retained: image.retained.clone(), sessions: image.sessions.clone() };
        let (changes, receive) = mpsc::channel();
        let (tell, safe) = watch::channel(0);
        let len = good.max(START.len() as u64);
        let writer = Writer { path: path.clone(), file, len, base: len, image: copy, tell, _lock: lock };
        let started = std::thread::Builder::new().name("mqtt-store".into()).spawn(move || writer.run(receive));
        started.map_err(failed)?;
        let keys = Arc::new(AtomicU64::new(last_key + 1));
        Ok((Self { changes, number: Arc::default(), keys, safe }, image))
    }

    pub(crate) fn key(&self) -> u64 {
        self.keys.fetch_add(1, Ordering::Relaxed)
    }

    /// Save a change. Gives its number for [`Store::safe`].
    pub(crate) fn save(&self, change: Change) -> u64 {
        // The lock keeps the numbers in the order of the changes.
        let mut number = self.number.lock().unwrap_or_else(|e| e.into_inner());
        *number += 1;
        let _ = self.changes.send((*number, change));
        *number
    }

    pub(crate) fn last(&self) -> u64 {
        *self.number.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Wait until the change with this number is on the disk.
    pub(crate) async fn safe(&self, number: u64) {
        let _ = self.safe.clone().wait_for(|safe| *safe >= number).await;
    }
}

struct Writer {
    path: PathBuf,
    file: File,
    len: u64,
    /// The length after it was last written anew.
    base: u64,
    image: Image,
    tell: watch::Sender<u64>,
    _lock: File,
}

/// Smaller files are not worth writing anew.
const SMALL: u64 = 16 * 1024 * 1024;

impl Writer {
    fn run(mut self, changes: mpsc::Receiver<(u64, Change)>) {
        let mut bytes = Vec::new();
        while let Ok((mut number, change)) = changes.recv() {
            let mut next = Some(change);
            while let Some(change) = next {
                change.write(&mut bytes);
                self.image.apply(change);
                next = None;
                if bytes.len() < 4 << 20 {
                    if let Ok((n, change)) = changes.try_recv() {
                        number = n;
                        next = Some(change);
                    }
                }
            }
            // Until it is saved, nothing is confirmed, so senders wait or send it again.
            while let Err(e) = self.add(&bytes) {
                tracing::error!("the MQTT store {} can't be written: {e}. Trying again", self.path.display());
                std::thread::sleep(Duration::from_secs(1));
            }
            bytes.clear();
            bytes.shrink_to(1 << 20);
            self.tell.send_replace(number);
            if self.len > SMALL && self.len > self.base * 2 {
                if let Err(e) = self.renew() {
                    tracing::error!("the MQTT store {} could not be made smaller: {e}", self.path.display());
                    self.base = self.len;
                }
            }
        }
    }

    fn add(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        // A try that failed may have left a part.
        self.file.set_len(self.len)?;
        self.file.seek(SeekFrom::Start(self.len))?;
        self.file.write_all(bytes)?;
        self.file.sync_data()?;
        self.len += bytes.len() as u64;
        Ok(())
    }

    fn renew(&mut self) -> std::io::Result<()> {
        let new = self.path.with_extension("new");
        let mut file = OpenOptions::new().create(true).truncate(true).read(true).write(true).open(&new)?;
        file.write_all(START)?;
        let len = START.len() as u64 + self.image.write(&mut file)?;
        file.sync_all()?;
        // Windows replaces only files that are closed.
        drop(file);
        let old = self.path.with_extension("new");
        self.file = match replace(&old, &self.path, &mut self.file) {
            Ok(file) => file,
            Err(e) => {
                self.file = OpenOptions::new().read(true).write(true).open(&self.path)?;
                return Err(e);
            }
        };
        (self.len, self.base) = (len, len);
        Ok(())
    }
}

fn replace(new: &Path, path: &Path, open: &mut File) -> std::io::Result<File> {
    // Let go of the old file by holding another one meanwhile.
    *open = OpenOptions::new().read(true).open(new)?;
    std::fs::rename(new, path)?;
    OpenOptions::new().read(true).write(true).open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(topic: &str, payload: &str) -> Arc<Msg> {
        Arc::new(Msg { topic: topic.into(), payload: Bytes::copy_from_slice(payload.as_bytes()), qos: QoS::AtLeastOnce, ..Default::default() })
    }

    fn info(key: u64) -> ItemInfo {
        ItemInfo { key, qos: QoS::AtLeastOnce, retain: false, ids: vec![], sent: None, received: false }
    }

    /// Wait until the thread of a store that was dropped is done.
    fn reopen(folder: &Path) -> (Store, Image) {
        for _ in 0..200 {
            if let Ok(open) = Store::open(folder) {
                return open;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the store stays locked");
    }

    #[tokio::test]
    async fn everything_is_there_after_a_restart() {
        let folder = tempfile::tempdir().unwrap();
        let (store, image) = Store::open(folder.path()).unwrap();
        assert!(image.sessions.is_empty());
        assert!(Store::open(folder.path()).err().unwrap().message().contains("another broker"));
        store.save(Change::Retain(msg("a", "1")));
        store.save(Change::Retain(msg("b", "2")));
        store.save(Change::Retain(msg("a", "")));
        store.save(Change::Session("s".into(), Saved { user: "u".into(), expiry: 9, ..Default::default() }));
        let keys = [store.key(), store.key()];
        for key in keys {
            store.save(Change::Queue { to: vec![("s".into(), info(key)), ("none".into(), info(key))], msg: msg("q", "x") });
        }
        store.save(Change::Sent { session: "s".into(), key: keys[1], id: 7, received: true });
        store.save(Change::Took { session: "s".into(), id: 3 });
        let last = store.save(Change::Done { session: "s".into(), key: keys[0] });
        store.safe(last).await;
        drop(store);
        let (store, image) = reopen(folder.path());
        assert_eq!(image.retained.len(), 1);
        assert_eq!(image.retained["b"].payload, "2");
        let session = &image.sessions["s"];
        assert_eq!((session.user.as_str(), session.expiry, session.took.contains(&3)), ("u", 9, true));
        assert_eq!(session.items.len(), 1);
        let (item, msg) = &session.items[&keys[1]];
        assert_eq!((item.sent, item.received, &msg.payload[..]), (Some(7), true, &b"x"[..]));
        assert!(store.key() > keys[1]);
    }

    #[tokio::test]
    async fn a_cut_off_end_is_left_out() {
        let folder = tempfile::tempdir().unwrap();
        let (store, _) = Store::open(folder.path()).unwrap();
        store.save(Change::Retain(msg("a", "1")));
        store.safe(store.save(Change::Retain(msg("b", "22222222")))).await;
        drop(store);
        drop(reopen(folder.path()));
        let path = folder.path().join("mqtt.store");
        let whole = std::fs::read(&path).unwrap();
        for cut in [1, 5, 9] {
            drop(reopen(folder.path()));
            std::thread::sleep(Duration::from_millis(50));
            std::fs::write(&path, &whole[..whole.len() - cut]).unwrap();
            let (store, image) = reopen(folder.path());
            assert!(image.retained.contains_key("a") && !image.retained.contains_key("b"));
            store.safe(store.save(Change::Retain(msg("c", "3")))).await;
            drop(store);
            assert!(reopen(folder.path()).1.retained.contains_key("c"), "it goes on after the cut");
        }
    }

    #[tokio::test]
    async fn old_changes_are_cleaned_up() {
        let folder = tempfile::tempdir().unwrap();
        let (store, _) = Store::open(folder.path()).unwrap();
        let big = "x".repeat(1 << 20);
        let mut last = 0;
        for n in 0..40 {
            last = store.save(Change::Retain(msg(&format!("t/{}", n % 2), &format!("{n}{big}"))));
        }
        store.safe(last).await;
        store.safe(store.save(Change::Retain(msg("end", "1")))).await;
        drop(store);
        let (_, image) = reopen(folder.path());
        assert!(image.retained["t/1"].payload.starts_with(b"39") && image.retained["end"].payload == "1");
        assert!(std::fs::metadata(folder.path().join("mqtt.store")).unwrap().len() < 30 << 20);
    }
}
