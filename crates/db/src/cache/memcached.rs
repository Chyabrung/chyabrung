use super::{not_a_number, CacheDriver};
use chyabrung_core::{Error, Result};
use std::io;
use std::sync::Mutex;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufStream};
use tokio::net::TcpStream;

type Conn = BufStream<TcpStream>;

const MAX_IDLE: usize = 16;
const THIRTY_DAYS: u64 = 60 * 60 * 24 * 30;

pub(super) struct MemcachedDriver {
    address: String,
    prefix: String,
    idle: Mutex<Vec<Conn>>,
}

struct Item {
    value: String,
    cas: Option<u64>,
}

enum Reply {
    Line(String),
    Item(Option<Item>),
}

fn exptime(ttl: Option<Duration>) -> u64 {
    let Some(ttl) = ttl else { return 0 };
    let secs = ttl.as_millis().div_ceil(1000).max(1) as u64;
    if secs <= THIRTY_DAYS {
        return secs;
    }
    (chyabrung_core::clock::now_ms() / 1000) as u64 + secs
}

async fn read_line(c: &mut Conn) -> io::Result<String> {
    let mut line = String::new();
    if c.read_line(&mut line).await? == 0 {
        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "the server closed the connection"));
    }
    Ok(line.trim_end_matches(['\r', '\n']).to_string())
}

async fn exchange(c: &mut Conn, request: &[u8], fetch: bool) -> io::Result<Reply> {
    c.write_all(request).await?;
    c.flush().await?;
    let line = read_line(c).await?;
    if !fetch {
        return Ok(Reply::Line(line));
    }
    if line == "END" {
        return Ok(Reply::Item(None));
    }
    let parts: Vec<&str> = line.strip_prefix("VALUE ").map(|rest| rest.split(' ').collect()).unwrap_or_default();
    let len: usize = parts.get(2).and_then(|n| n.parse().ok()).ok_or_else(|| io::Error::other(format!("unexpected reply `{line}`")))?;
    let cas = parts.get(3).and_then(|n| n.parse().ok());
    let mut data = vec![0; len + 2];
    c.read_exact(&mut data).await?;
    data.truncate(len);
    let end = read_line(c).await?;
    if end != "END" {
        return Err(io::Error::other(format!("unexpected reply `{end}`")));
    }
    let value = String::from_utf8(data).map_err(io::Error::other)?;
    Ok(Reply::Item(Some(Item { value, cas })))
}

impl MemcachedDriver {
    pub(super) fn new(address: &str, prefix: String) -> Self {
        Self { address: address.to_string(), prefix, idle: Mutex::new(Vec::new()) }
    }

    fn key(&self, key: &str) -> Result<String> {
        let full = format!("{}{key}", self.prefix);
        if full.len() > 250 || full.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(Error::internal(format!(
                "Memcached keys can't have spaces and must be at most 250 characters (with the prefix): `{key}`"
            )));
        }
        Ok(full)
    }

    fn failed(&self, e: impl std::fmt::Display) -> Error {
        Error::unavailable(format!("The Memcached cache at `{}` failed: {e}. Is it running?", self.address))
    }

    async fn connect(&self) -> Result<Conn> {
        if let Some(c) = self.idle.lock().unwrap_or_else(|e| e.into_inner()).pop() {
            return Ok(c);
        }
        let stream = tokio::time::timeout(Duration::from_secs(5), TcpStream::connect(&self.address))
            .await
            .map_err(|_| self.failed("connecting timed out"))?
            .map_err(|e| self.failed(e))?;
        let _ = stream.set_nodelay(true);
        Ok(BufStream::new(stream))
    }

    async fn roundtrip(&self, request: &[u8], fetch: bool) -> Result<Reply> {
        let mut c = self.connect().await?;
        let reply = exchange(&mut c, request, fetch).await.map_err(|e| self.failed(e))?;
        let mut idle = self.idle.lock().unwrap_or_else(|e| e.into_inner());
        if idle.len() < MAX_IDLE {
            idle.push(c);
        }
        Ok(reply)
    }

    async fn line(&self, request: String) -> Result<String> {
        match self.roundtrip(request.as_bytes(), false).await? {
            Reply::Line(l) => Ok(l),
            Reply::Item(_) => Err(self.failed("unexpected reply")),
        }
    }

    async fn fetch(&self, command: &str, key: &str) -> Result<Option<Item>> {
        match self.roundtrip(format!("{command} {key}\r\n").as_bytes(), true).await? {
            Reply::Item(item) => Ok(item),
            Reply::Line(_) => Err(self.failed("unexpected reply")),
        }
    }

    async fn store(&self, command: &str, key: &str, value: &str, ttl: Option<Duration>, cas: Option<u64>) -> Result<bool> {
        let cas = cas.map(|c| format!(" {c}")).unwrap_or_default();
        let mut request = format!("{command} {key} 0 {} {}{cas}\r\n", exptime(ttl), value.len()).into_bytes();
        request.extend_from_slice(value.as_bytes());
        request.extend_from_slice(b"\r\n");
        match self.roundtrip(&request, false).await? {
            Reply::Line(l) if l == "STORED" => Ok(true),
            Reply::Line(l) if matches!(l.as_str(), "NOT_STORED" | "EXISTS" | "NOT_FOUND") => Ok(false),
            Reply::Line(l) => Err(self.failed(format!("it replied `{l}`"))),
            Reply::Item(_) => Err(self.failed("unexpected reply")),
        }
    }
}

#[async_trait::async_trait]
impl CacheDriver for MemcachedDriver {
    async fn get(&self, key: &str) -> Result<Option<String>> {
        let k = self.key(key)?;
        Ok(self.fetch("get", &k).await?.map(|i| i.value))
    }

    async fn put(&self, key: &str, value: String, ttl: Option<Duration>) -> Result<()> {
        let k = self.key(key)?;
        self.store("set", &k, &value, ttl, None).await.map(|_| ())
    }

    async fn add(&self, key: &str, value: String, ttl: Option<Duration>) -> Result<bool> {
        let k = self.key(key)?;
        self.store("add", &k, &value, ttl, None).await
    }

    async fn increment(&self, key: &str, by: i64) -> Result<Option<i64>> {
        let k = self.key(key)?;
        let command = if by >= 0 { "incr" } else { "decr" };
        let reply = self.line(format!("{command} {k} {}\r\n", by.unsigned_abs())).await?;
        if reply == "NOT_FOUND" {
            return Ok(None);
        }
        if reply.starts_with("CLIENT_ERROR") {
            return Err(not_a_number(key));
        }
        reply.parse::<i64>().map(Some).map_err(|_| self.failed(format!("it replied `{reply}`")))
    }

    async fn touch(&self, key: &str, ttl: Duration) -> Result<bool> {
        let k = self.key(key)?;
        match self.line(format!("touch {k} {}\r\n", exptime(Some(ttl)))).await?.as_str() {
            "TOUCHED" => Ok(true),
            "NOT_FOUND" => Ok(false),
            other => Err(self.failed(format!("it replied `{other}`"))),
        }
    }

    async fn forget(&self, key: &str) -> Result<bool> {
        let k = self.key(key)?;
        match self.line(format!("delete {k}\r\n")).await?.as_str() {
            "DELETED" => Ok(true),
            "NOT_FOUND" => Ok(false),
            other => Err(self.failed(format!("it replied `{other}`"))),
        }
    }

    async fn flush(&self) -> Result<()> {
        match self.line("flush_all\r\n".into()).await?.as_str() {
            "OK" => Ok(()),
            other => Err(self.failed(format!("it replied `{other}`"))),
        }
    }

    async fn compare_and_swap(&self, key: &str, expected: Option<&str>, value: String, ttl: Option<Duration>) -> Result<bool> {
        let k = self.key(key)?;
        let Some(expected) = expected else { return self.store("add", &k, &value, ttl, None).await };
        match self.fetch("gets", &k).await? {
            Some(Item { value: current, cas: Some(cas) }) if current == expected => self.store("cas", &k, &value, ttl, Some(cas)).await,
            _ => Ok(false),
        }
    }
}
