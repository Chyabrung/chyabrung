//! Who may connect, and what they may do.

use crate::login::same;
use crate::net::Certificate;
use crate::packet::{Properties, Version};
use crate::topic::{covers, includes};
use bytes::Bytes;
use chyabrung_core::{Error, Result};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::future::Future;
use std::net::IpAddr;
use std::time::{Duration, SystemTime};
use tokio::time::Instant;

/// Who a client is and what it may do. A new account may do nothing: allow
/// its topics with [`Account::publish`], [`Account::subscribe`] or [`Account::topics`].
///
/// ```
/// # use chyabrung_mqtt::Account;
/// Account::new("sensor").password("secret").publish("home/{client}/#");
/// ```
///
/// `{user}` and `{client}` stand for the name of the account and the client id.
#[derive(Clone, Default)]
pub struct Account {
    pub(crate) name: String,
    password: Option<Secret>,
    publish: Vec<String>,
    subscribe: Vec<String>,
    deny: Vec<String>,
    pub(crate) max_clients: Option<usize>,
    pub(crate) rate: Option<u32>,
    pub(crate) until: Option<SystemTime>,
}

#[derive(Clone)]
enum Secret {
    Plain([u8; 32]),
    #[cfg(feature = "auth")]
    Hash(String),
}

impl std::fmt::Debug for Account {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Account")
            .field("name", &self.name)
            .field("publish", &self.publish)
            .field("subscribe", &self.subscribe)
            .field("deny", &self.deny)
            .finish_non_exhaustive()
    }
}

/// What a client wants to do with a topic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Send a message to it.
    Publish,
    /// Receive its messages.
    Subscribe,
}

impl Account {
    /// An account that may do nothing yet.
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into(), ..Default::default() }
    }

    /// Its password, for [`Broker::account`](crate::Broker::account).
    pub fn password(mut self, password: impl AsRef<[u8]>) -> Self {
        self.password = Some(Secret::Plain(Sha256::digest(password).into()));
        self
    }

    /// The Argon2 hash of its password, from `password::hash`.
    #[cfg(feature = "auth")]
    pub fn password_hash(mut self, hash: impl Into<String>) -> Self {
        self.password = Some(Secret::Hash(hash.into()));
        self
    }

    /// It may send to these topics.
    pub fn publish(mut self, filter: impl Into<String>) -> Self {
        self.publish.push(filter.into());
        self
    }

    /// It may receive from these topics.
    pub fn subscribe(mut self, filter: impl Into<String>) -> Self {
        self.subscribe.push(filter.into());
        self
    }

    /// It may send to these topics and receive from them.
    pub fn topics(self, filter: impl Into<String>) -> Self {
        let filter = filter.into();
        self.publish(filter.clone()).subscribe(filter)
    }

    /// It may use every topic.
    pub fn full_access(self) -> Self {
        self.topics("#")
    }

    /// It may not use these topics, whatever else it is allowed.
    pub fn deny(mut self, filter: impl Into<String>) -> Self {
        self.deny.push(filter.into());
        self
    }

    /// How many clients may be connected with this account.
    pub fn max_clients(mut self, count: usize) -> Self {
        self.max_clients = Some(count);
        self
    }

    /// How many messages each of its clients may send in a second. Faster
    /// ones are slowed down.
    pub fn messages_per_second(mut self, count: u32) -> Self {
        self.rate = Some(count.max(1));
        self
    }

    /// End its connections at this time, such as when a token expires.
    pub fn until(mut self, time: SystemTime) -> Self {
        self.until = Some(time);
        self
    }

    async fn knows(&self, password: Option<&[u8]>) -> bool {
        match (&self.password, password) {
            (Some(Secret::Plain(hash)), Some(password)) => same(hash, &Sha256::digest(password)),
            #[cfg(feature = "auth")]
            (Some(Secret::Hash(hash)), Some(password)) => match std::str::from_utf8(password) {
                Ok(password) => chyabrung_auth::password::verify_async(password.to_string(), hash.clone()).await,
                Err(_) => false,
            },
            _ => false,
        }
    }

    /// Fill in `{user}` and `{client}`. A rule with a name that could change
    /// its meaning, such as `#`, is left out.
    pub(crate) fn for_client(mut self, client: &str) -> Result<Self> {
        let user = self.name.clone();
        let safe = |name: &str| !name.is_empty() && !name.contains(['/', '+', '#', '{', '$']);
        let fill = |rules: &mut Vec<String>| -> Result<bool> {
            let before = rules.len();
            rules.retain(|r| (!r.contains("{user}") || safe(&user)) && (!r.contains("{client}") || safe(client)));
            let complete = rules.len() == before;
            for rule in rules.iter_mut() {
                *rule = rule.replace("{user}", &user).replace("{client}", client);
                if !crate::topic::is_filter(rule) {
                    return Err(Error::internal(format!("the account `{user}` has a rule that is not a topic: `{rule}`")));
                }
            }
            Ok(complete)
        };
        fill(&mut self.publish)?;
        fill(&mut self.subscribe)?;
        // Leaving out a `deny` would allow more.
        if !fill(&mut self.deny)? {
            return Err(Error::forbidden("this name can't be used here"));
        }
        Ok(self)
    }

    /// Whether the rules allow it. `$` topics belong to the broker.
    pub(crate) fn allows(&self, action: Action, topic: &str) -> bool {
        match action {
            Action::Publish => {
                !topic.starts_with('$') && self.publish.iter().any(|r| covers(r, topic)) && !self.deny.iter().any(|r| covers(r, topic))
            }
            Action::Subscribe => {
                self.subscribe.iter().any(|r| includes(r, topic)) && !self.deny.iter().any(|r| includes(r, topic))
            }
        }
    }

    /// Whether a message may be given to this account: a wide subscription can
    /// hold topics that are denied.
    pub(crate) fn hides(&self, topic: &str) -> bool {
        self.deny.iter().any(|r| covers(r, topic))
    }
}

/// A client that wants to connect.
#[derive(Debug, Clone)]
#[non_exhaustive]
#[allow(missing_docs)]
pub struct Visitor {
    pub client_id: String,
    pub user: Option<String>,
    /// Its password or token.
    pub password: Option<Password>,
    pub ip: IpAddr,
    /// Whether the connection is encrypted.
    pub encrypted: bool,
    /// The certificate it showed. The broker checked it.
    pub certificate: Option<Certificate>,
    pub version: Version,
    /// The user properties it sent.
    pub properties: Vec<(String, String)>,
}

/// The password of a [`Visitor`]. It does not show up in logs.
#[derive(Clone)]
pub struct Password(pub(crate) Bytes);

impl Password {
    /// The password as text, or nothing when it is not text.
    pub fn text(&self) -> &str {
        std::str::from_utf8(&self.0).unwrap_or_default()
    }

    /// Its bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.0
    }
}

impl std::fmt::Debug for Password {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Password(..)")
    }
}

impl Visitor {
    /// The password or token as text. Fails when there is none.
    pub fn token(&self) -> Result<&str> {
        let token = self.password.as_ref().map(Password::text).unwrap_or_default();
        if token.is_empty() { Err(Error::unauthorized("a password or token is needed")) } else { Ok(token) }
    }
}

/// Decides who may connect: an `async` closure from [`Visitor`] to
/// [`Account`], or your own type. An error refuses the client.
#[async_trait::async_trait]
pub trait Login: Send + Sync + 'static {
    /// The account of this client.
    async fn login(&self, visitor: &Visitor) -> Result<Account>;
}

#[async_trait::async_trait]
impl<F, Fut> Login for F
where
    F: Fn(Visitor) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<Account>> + Send + 'static,
{
    async fn login(&self, visitor: &Visitor) -> Result<Account> {
        self(visitor.clone()).await
    }
}

pub(crate) fn refused() -> Error {
    Error::unauthorized("wrong user name or password")
}

/// The accounts written in the code.
#[derive(Default)]
pub(crate) struct Accounts(pub HashMap<String, Account>);

#[async_trait::async_trait]
impl Login for Accounts {
    async fn login(&self, visitor: &Visitor) -> Result<Account> {
        let account = visitor.user.as_ref().and_then(|u| self.0.get(u)).ok_or_else(refused)?;
        match account.knows(visitor.password.as_ref().map(Password::bytes)).await {
            true => Ok(account.clone()),
            false => Err(refused()),
        }
    }
}

/// Checks tokens made with [`Jwt`](chyabrung_auth::Jwt), sent as the password.
/// The connection ends when the token expires.
#[cfg(feature = "auth")]
pub struct JwtLogin<F> {
    jwt: chyabrung_auth::Jwt,
    account: F,
}

#[cfg(feature = "auth")]
impl<F> std::fmt::Debug for JwtLogin<F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("JwtLogin")
    }
}

#[cfg(feature = "auth")]
impl<F: Fn(chyabrung_auth::Identity) -> Account + Send + Sync + 'static> JwtLogin<F> {
    /// Say which account a token belongs to:
    /// `JwtLogin::new(Jwt::from_env()?, |who| Account::new(who.id).topics("home/#"))`.
    pub fn new(jwt: chyabrung_auth::Jwt, account: F) -> Self {
        Self { jwt, account }
    }
}

#[cfg(feature = "auth")]
#[async_trait::async_trait]
impl<F: Fn(chyabrung_auth::Identity) -> Account + Send + Sync + 'static> Login for JwtLogin<F> {
    async fn login(&self, visitor: &Visitor) -> Result<Account> {
        let token = visitor.token()?;
        let identity = self.jwt.verify::<chyabrung_auth::Identity>(token)?;
        let claims = self.jwt.verify::<serde_json::Value>(token)?;
        let account = (self.account)(identity);
        Ok(ends(account, &claims))
    }
}

/// End the connection when the token does.
fn ends(account: Account, claims: &serde_json::Value) -> Account {
    match claims["exp"].as_u64() {
        Some(at) => account.until(SystemTime::UNIX_EPOCH + Duration::from_secs(at)),
        None => account,
    }
}

/// Asks an OAuth 2.0 server about the token a client sent as its password
/// (token introspection, RFC 7662).
pub struct OAuthLogin<F> {
    url: String,
    id: String,
    secret: String,
    account: F,
}

impl<F> std::fmt::Debug for OAuthLogin<F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuthLogin").field("url", &self.url).finish_non_exhaustive()
    }
}

impl<F: Fn(&serde_json::Value) -> Result<Account> + Send + Sync + 'static> OAuthLogin<F> {
    /// The introspection address, how this broker logs in there, and which
    /// account a token belongs to: `|token| Ok(Account::new(token["sub"].as_str().unwrap_or_default()))`.
    pub fn new(url: impl Into<String>, client_id: impl Into<String>, client_secret: impl Into<String>, account: F) -> Self {
        Self { url: url.into(), id: client_id.into(), secret: client_secret.into(), account }
    }
}

#[async_trait::async_trait]
impl<F: Fn(&serde_json::Value) -> Result<Account> + Send + Sync + 'static> Login for OAuthLogin<F> {
    async fn login(&self, visitor: &Visitor) -> Result<Account> {
        let form = [("token", visitor.token()?), ("client_id", &self.id), ("client_secret", &self.secret)];
        let down = |e: String| Error::unavailable(format!("the login server can't be asked: {e}"));
        let answer = chyabrung_core::client::post(&self.url).form(form).accept_json().send().await.map_err(|e| down(e.to_string()))?;
        if !answer.successful() {
            return Err(down(format!("it answered {}", answer.status())));
        }
        let token: serde_json::Value = answer.json().map_err(|e| down(e.to_string()))?;
        if token["active"] != true {
            return Err(Error::unauthorized("the token is not valid"));
        }
        Ok(ends((self.account)(&token)?, &token))
    }
}

/// An address such as `10.0.0.0/8`, `192.168.1.7` or `fd00::/8`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Net {
    ip: IpAddr,
    bits: u8,
}

impl Net {
    pub(crate) fn parse(text: &str) -> Result<Self> {
        let wrong = || Error::internal(format!("`{text}` is not an IP address or a network such as `10.0.0.0/8`"));
        let (ip, bits) = text.split_once('/').map_or((text, None), |(ip, bits)| (ip, Some(bits)));
        let ip: IpAddr = ip.trim().parse::<IpAddr>().map_err(|_| wrong())?.to_canonical();
        let most = if ip.is_ipv4() { 32 } else { 128 };
        let bits = bits.map_or(Ok(most), |b| b.trim().parse().map_err(|_| wrong()))?;
        if bits > most { Err(wrong()) } else { Ok(Self { ip, bits }) }
    }

    pub(crate) fn has(&self, ip: IpAddr) -> bool {
        match (self.ip, ip.to_canonical()) {
            (IpAddr::V4(net), IpAddr::V4(ip)) => {
                let mask = u32::MAX.checked_shl(32 - u32::from(self.bits)).unwrap_or(0);
                u32::from(net) & mask == u32::from(ip) & mask
            }
            (IpAddr::V6(net), IpAddr::V6(ip)) => {
                let mask = u128::MAX.checked_shl(128 - u32::from(self.bits)).unwrap_or(0);
                u128::from(net) & mask == u128::from(ip) & mask
            }
            _ => false,
        }
    }
}

/// One visitor: an IPv6 network counts as one, because each home has a whole one.
fn visitor_of(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(ip) => IpAddr::V6((u128::from(ip) & !(u128::MAX >> 64)).into()),
        ip => ip,
    }
}

/// Counts wrong logins and new connections of each address.
pub(crate) struct Guard {
    /// So many wrong logins in this time lock an address out for that time.
    pub tries: u32,
    pub lockout: Duration,
    pub per_minute: Option<u32>,
    wrong: HashMap<IpAddr, (u32, Instant)>,
    new: HashMap<IpAddr, (u32, Instant)>,
}

/// More addresses than this are not remembered.
const MOST_ADDRESSES: usize = 100_000;
const MINUTE: Duration = Duration::from_secs(60);

impl Guard {
    pub(crate) fn new(tries: u32, lockout: Duration, per_minute: Option<u32>) -> Self {
        Self { tries, lockout, per_minute, wrong: HashMap::new(), new: HashMap::new() }
    }

    pub(crate) fn is_locked_out(&self, ip: IpAddr) -> bool {
        self.tries > 0 && self.wrong.get(&visitor_of(ip)).is_some_and(|(n, at)| *n >= self.tries && at.elapsed() < self.lockout)
    }

    /// Note a wrong login. `true` when it locks the address out. A right login
    /// does not take it back: whoever has one account could go on guessing others.
    pub(crate) fn wrong(&mut self, ip: IpAddr) -> bool {
        if self.wrong.len() >= MOST_ADDRESSES {
            self.tidy();
        }
        let lockout = self.lockout;
        let (count, since) = self.wrong.entry(visitor_of(ip)).or_insert((0, Instant::now()));
        if since.elapsed() >= lockout {
            (*count, *since) = (0, Instant::now());
        }
        *count += 1;
        let locks = *count == self.tries;
        if locks {
            *since = Instant::now();
        }
        locks
    }

    /// Note a new connection. `false` when there are too many.
    pub(crate) fn connects(&mut self, ip: IpAddr) -> bool {
        let Some(most) = self.per_minute else { return true };
        if self.new.len() >= MOST_ADDRESSES {
            self.tidy();
        }
        let (count, since) = self.new.entry(visitor_of(ip)).or_insert((0, Instant::now()));
        if since.elapsed() >= MINUTE {
            (*count, *since) = (0, Instant::now());
        }
        *count += 1;
        *count <= most
    }

    pub(crate) fn tidy(&mut self) {
        let lockout = self.lockout;
        self.wrong.retain(|_, (_, at)| at.elapsed() < lockout);
        self.new.retain(|_, (_, at)| at.elapsed() < MINUTE);
        for map in [&mut self.wrong, &mut self.new] {
            if map.len() >= MOST_ADDRESSES {
                map.clear();
            }
        }
    }
}

/// Lets through so many a second, and some more at once.
pub(crate) struct Pace {
    rate: f64,
    left: f64,
    at: Instant,
}

impl Pace {
    pub(crate) fn new(rate: u32) -> Self {
        Self { rate: f64::from(rate), left: f64::from(rate), at: Instant::now() }
    }

    /// Wait until the next one may go.
    pub(crate) async fn wait(&mut self) {
        let now = Instant::now();
        self.left = (self.left + (now - self.at).as_secs_f64() * self.rate).min(self.rate);
        self.at = now;
        self.left -= 1.0;
        if self.left < 0.0 {
            tokio::time::sleep(Duration::from_secs_f64(-self.left / self.rate)).await;
        }
    }
}

/// A client that is connected.
#[derive(Debug, Clone)]
#[non_exhaustive]
#[allow(missing_docs)]
pub struct ConnectedClient {
    pub client_id: String,
    /// The name of its account.
    pub user: String,
    pub ip: IpAddr,
    pub version: Version,
}

/// Something that happened at the broker, for a log of your own.
#[derive(Debug, Clone)]
#[non_exhaustive]
#[allow(missing_docs)]
pub enum Audit {
    Connected(ConnectedClient),
    Disconnected { client: ConnectedClient, reason: String },
    /// A client was not let in.
    Refused { client_id: String, user: Option<String>, ip: IpAddr, reason: String },
    /// Too many wrong logins: this address has to wait.
    LockedOut { ip: IpAddr },
    /// A client wanted to use a topic it may not use.
    Denied { client: ConnectedClient, action: Action, topic: String },
    Subscribed { client: ConnectedClient, filter: String },
    Unsubscribed { client: ConnectedClient, filter: String },
}

/// The values a login method may look at besides its own data.
pub(crate) fn visitor_properties(properties: &Properties) -> Vec<(String, String)> {
    properties.user.clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_account_may_do_nothing() {
        let account = Account::new("a").for_client("c").unwrap();
        assert!(!account.allows(Action::Publish, "x") && !account.allows(Action::Subscribe, "x"));
    }

    #[test]
    fn names_can_not_widen_a_rule() {
        let account = |client| Account::new("ann").topics("home/{user}/{client}/#").topics("open").for_client(client).unwrap();
        assert!(account("c1").allows(Action::Publish, "home/ann/c1/x"));
        assert!(!account("c1").allows(Action::Publish, "home/ann/c2/x"));
        for bad in ["+", "#", "a/b", "{user}", ""] {
            let account = account(bad);
            assert!(!account.allows(Action::Subscribe, "home/ann/+/#") && !account.allows(Action::Publish, "home/ann/a/b"), "{bad}");
            assert!(account.allows(Action::Publish, "open"));
        }
        assert!(Account::new("#").deny("{user}/x").for_client("c").is_err());
    }

    #[test]
    fn rules_cover_whole_subscriptions() {
        let account = Account::new("a").subscribe("home/+/t").deny("home/safe/t").publish("#").for_client("c").unwrap();
        assert!(account.allows(Action::Subscribe, "home/+/t") && account.allows(Action::Subscribe, "home/x/t"));
        assert!(!account.allows(Action::Subscribe, "home/#") && !account.allows(Action::Subscribe, "#"));
        assert!(!account.allows(Action::Subscribe, "home/safe/t") && account.hides("home/safe/t"));
        assert!(!account.allows(Action::Publish, "$SYS/x"));
    }

    #[test]
    fn networks_hold_addresses() {
        let has = |net: &str, ip: &str| Net::parse(net).unwrap().has(ip.parse().unwrap());
        assert!(has("10.0.0.0/8", "10.9.9.9") && !has("10.0.0.0/8", "11.0.0.1"));
        assert!(has("10.0.0.0/8", "::ffff:10.0.0.1"), "an IPv4 address in an IPv6 socket");
        assert!(has("0.0.0.0/0", "1.2.3.4") && !has("0.0.0.0/0", "::1"));
        assert!(has("fd00::/8", "fd12::1") && has("::1", "::1") && !has("::1", "::2"));
        assert!(Net::parse("10.0.0.0/33").is_err() && Net::parse("x").is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn wrong_logins_lock_an_address_out() {
        let mut guard = Guard::new(3, Duration::from_secs(60), Some(2));
        let (ip, other): (IpAddr, IpAddr) = ("2001:db8::1".parse().unwrap(), "2001:db8:0:1::1".parse().unwrap());
        assert!(!guard.wrong(ip) && !guard.wrong("2001:db8::2".parse().unwrap()) && !guard.is_locked_out(ip));
        assert!(guard.wrong(ip) && guard.is_locked_out(ip) && !guard.is_locked_out(other));
        tokio::time::advance(Duration::from_secs(61)).await;
        assert!(!guard.is_locked_out(ip));
        assert!(guard.connects(ip) && guard.connects(ip) && !guard.connects(ip) && guard.connects(other));
    }
}
