//! Logins in several steps (enhanced authentication of MQTT 5), with SCRAM built in.

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use chyabrung_core::{Error, Result};
use futures_util::future::BoxFuture;
use hmac::{Hmac, Mac};
use rand::RngCore;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::Arc;

/// How a client logs in over several steps. Give it to `Options::method`.
pub trait ClientMethod: Send + Sync + 'static {
    /// Its name, which the server must know too, such as `SCRAM-SHA-256`.
    fn name(&self) -> String;
    /// Start a login. Called for every connection.
    fn start(&self) -> Box<dyn ClientLogin>;
}

/// One login of a [`ClientMethod`].
pub trait ClientLogin: Send {
    /// The data to open with.
    fn first(&mut self) -> Result<Vec<u8>>;
    /// Answer what the server sent.
    fn next(&mut self, challenge: Vec<u8>) -> BoxFuture<'_, Result<Vec<u8>>>;
    /// Check the last data of the server, sent when it let the client in.
    fn finish(&mut self, _data: Option<Vec<u8>>) -> Result<()> {
        Ok(())
    }
}

/// How a broker checks a login over several steps. Give it to `Broker::method`.
pub trait ServerMethod: Send + Sync + 'static {
    /// Its name, which clients must use.
    fn name(&self) -> String;
    /// Start a login. Called for every connection.
    fn start(&self) -> Box<dyn ServerLogin>;
}

/// One login of a [`ServerMethod`].
pub trait ServerLogin: Send + Sync {
    /// Read what the client sent and say how it goes on. An error refuses it.
    fn step(&mut self, data: Vec<u8>) -> BoxFuture<'_, Result<Step>>;
}

/// What a broker does after a step of a login.
#[derive(Debug)]
pub enum Step {
    /// Ask the client for more.
    Continue(Vec<u8>),
    /// The client is this user. The data is sent along.
    Done {
        /// The name of the user.
        user: String,
        /// The last data for the client.
        data: Option<Vec<u8>>,
    },
}

/// Passwords that are never sent, not even encrypted (`SCRAM-SHA-256`).
///
/// For a broker: [`Scram::users`]. For a client: [`Scram::login`].
#[derive(Clone)]
pub struct Scram {
    who: Who,
}

#[derive(Clone)]
enum Who {
    Client(String, String),
    Server(Arc<Keys>),
}

struct Keys {
    users: HashMap<String, Key>,
    /// Makes a salt for users that don't exist, always the same for a name.
    unknown: [u8; 32],
}

struct Key {
    salt: Vec<u8>,
    stored: [u8; 32],
    server: [u8; 32],
}

const ROUNDS: u32 = 4096;
const METHOD: &str = "SCRAM-SHA-256";

impl std::fmt::Debug for Scram {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Scram")
    }
}

fn sign(key: &[u8], data: &[u8]) -> [u8; 32] {
    // HMAC takes keys of every length.
    let mut mac = Hmac::<Sha256>::new_from_slice(key).unwrap_or_else(|_| unreachable!("HMAC takes every key"));
    mac.update(data);
    mac.finalize().into_bytes().into()
}

/// Whether two secrets are the same, taking the same time for every answer.
pub(crate) fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |diff, (a, b)| diff | (a ^ b)) == 0
}

fn salted(password: &str, salt: &[u8], rounds: u32) -> [u8; 32] {
    let mut block = sign(password.as_bytes(), &[salt, &1u32.to_be_bytes()].concat());
    let mut all = block;
    for _ in 1..rounds {
        block = sign(password.as_bytes(), &block);
        all.iter_mut().zip(block).for_each(|(a, b)| *a ^= b);
    }
    all
}

fn xor(a: [u8; 32], b: [u8; 32]) -> [u8; 32] {
    std::array::from_fn(|i| a[i] ^ b[i])
}

fn nonce() -> String {
    let mut bytes = [0u8; 18];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    STANDARD.encode(bytes)
}

fn name(user: &str) -> String {
    user.replace('=', "=3D").replace(',', "=2C")
}

fn value<'a>(text: &'a str, key: &str) -> Result<&'a str> {
    let found = text.split(',').find_map(|p| p.strip_prefix(key)?.strip_prefix('='));
    found.ok_or_else(|| Error::unauthorized("the login data can't be read"))
}

fn read(data: Vec<u8>) -> Result<String> {
    String::from_utf8(data).map_err(|_| Error::unauthorized("the login data can't be read"))
}

impl Scram {
    /// For a client: who logs in.
    pub fn login(user: impl Into<String>, password: impl Into<String>) -> Self {
        Self { who: Who::Client(user.into(), password.into()) }
    }

    /// For a broker: the users and their passwords. Only keys made from the
    /// passwords are kept.
    pub fn users<U: Into<String>, P: AsRef<str>>(users: impl IntoIterator<Item = (U, P)>) -> Self {
        let users = users.into_iter().map(|(user, password)| {
            let mut salt = vec![0u8; 16];
            rand::rngs::OsRng.fill_bytes(&mut salt);
            let salted = salted(password.as_ref(), &salt, ROUNDS);
            let stored = Sha256::digest(sign(&salted, b"Client Key")).into();
            (user.into(), Key { salt, stored, server: sign(&salted, b"Server Key") })
        });
        let mut unknown = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut unknown);
        Self { who: Who::Server(Arc::new(Keys { users: users.collect(), unknown })) }
    }
}

struct ScramClient {
    user: String,
    password: String,
    nonce: String,
    /// The signature the server must show: it knows the password too.
    expected: Option<[u8; 32]>,
}

impl ClientMethod for Scram {
    fn name(&self) -> String {
        METHOD.into()
    }

    fn start(&self) -> Box<dyn ClientLogin> {
        let (user, password) = match &self.who {
            Who::Client(user, password) => (user.clone(), password.clone()),
            Who::Server(_) => Default::default(),
        };
        Box::new(ScramClient { user, password, nonce: nonce(), expected: None })
    }
}

impl ClientLogin for ScramClient {
    fn first(&mut self) -> Result<Vec<u8>> {
        Ok(format!("n,,n={},r={}", name(&self.user), self.nonce).into_bytes())
    }

    fn next(&mut self, challenge: Vec<u8>) -> BoxFuture<'_, Result<Vec<u8>>> {
        Box::pin(async move {
            let challenge = read(challenge)?;
            let both = value(&challenge, "r")?;
            let salt = STANDARD.decode(value(&challenge, "s")?).map_err(|_| Error::unauthorized("the login data can't be read"))?;
            let rounds: u32 = value(&challenge, "i")?.parse().unwrap_or(0);
            // A false server could ask for so many rounds that the client hangs, or so few that the password can be guessed.
            if !both.starts_with(&self.nonce) || both.len() == self.nonce.len() || !(ROUNDS..=1_000_000).contains(&rounds) {
                return Err(Error::unauthorized("the server's login data is not valid"));
            }
            let password = self.password.clone();
            let salted = tokio::task::spawn_blocking(move || salted(&password, &salt, rounds)).await.map_err(Error::from_err)?;
            let key = sign(&salted, b"Client Key");
            let last = format!("c=biws,r={both}");
            let signed = format!("n={},r={},{challenge},{last}", name(&self.user), self.nonce);
            let proof = xor(key, sign(&Sha256::digest(key), signed.as_bytes()));
            self.expected = Some(sign(&sign(&salted, b"Server Key"), signed.as_bytes()));
            Ok(format!("{last},p={}", STANDARD.encode(proof)).into_bytes())
        })
    }

    fn finish(&mut self, data: Option<Vec<u8>>) -> Result<()> {
        let shown = read(data.unwrap_or_default()).ok().and_then(|d| STANDARD.decode(value(&d, "v").ok()?).ok());
        match (shown, self.expected) {
            (Some(shown), Some(expected)) if same(&shown, &expected) => Ok(()),
            _ => Err(Error::unauthorized("the server could not prove that it knows the password")),
        }
    }
}

struct ScramServer {
    keys: Arc<Keys>,
    /// The user, the nonce of both, and what was said so far.
    open: Option<(String, String, String)>,
}

impl ServerMethod for Scram {
    fn name(&self) -> String {
        METHOD.into()
    }

    fn start(&self) -> Box<dyn ServerLogin> {
        let keys = match &self.who {
            Who::Server(keys) => keys.clone(),
            Who::Client(..) => Arc::new(Keys { users: HashMap::new(), unknown: [0; 32] }),
        };
        Box::new(ScramServer { keys, open: None })
    }
}

impl ScramServer {
    fn answer(&mut self, data: Vec<u8>) -> Result<Step> {
        let data = read(data)?;
        let Some((user, both, said)) = self.open.take() else {
            let bare = data.strip_prefix("n,,").ok_or_else(|| Error::unauthorized("the login data can't be read"))?;
            let user = value(bare, "n")?.replace("=2C", ",").replace("=3D", "=");
            let both = format!("{}{}", value(bare, "r")?, nonce());
            let salt = match self.keys.users.get(&user) {
                Some(key) => key.salt.clone(),
                None => sign(&self.keys.unknown, user.as_bytes())[..16].to_vec(),
            };
            let challenge = format!("r={both},s={},i={ROUNDS}", STANDARD.encode(salt));
            self.open = Some((user, both, format!("{bare},{challenge}")));
            return Ok(Step::Continue(challenge.into_bytes()));
        };
        let refused = || Error::unauthorized("wrong user name or password");
        let (last, proof) = data.rsplit_once(",p=").ok_or_else(refused)?;
        let proof: [u8; 32] = STANDARD.decode(proof).ok().and_then(|p| p.try_into().ok()).ok_or_else(refused)?;
        if value(last, "r")? != both || value(last, "c")? != "biws" {
            return Err(refused());
        }
        let key = self.keys.users.get(&user).ok_or_else(refused)?;
        let signed = format!("{said},{last}");
        let shown = Sha256::digest(xor(proof, sign(&key.stored, signed.as_bytes())));
        if !same(&shown, &key.stored) {
            return Err(refused());
        }
        let signature = STANDARD.encode(sign(&key.server, signed.as_bytes()));
        Ok(Step::Done { user, data: Some(format!("v={signature}").into_bytes()) })
    }
}

impl ServerLogin for ScramServer {
    fn step(&mut self, data: Vec<u8>) -> BoxFuture<'_, Result<Step>> {
        let step = self.answer(data);
        Box::pin(async move { step })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_made_as_the_standard_says() {
        // The example of RFC 7677.
        let salt = STANDARD.decode("W22ZaJ0SNY7soEsUEjb6gQ==").unwrap();
        let salted = salted("pencil", &salt, 4096);
        let said = "n=user,r=rOprNGfwEbeRWgbNEkqO,r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,s=W22ZaJ0SNY7soEsUEjb6gQ==,i=4096,c=biws,r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0";
        let key = sign(&salted, b"Client Key");
        let proof = xor(key, sign(&Sha256::digest(key), said.as_bytes()));
        assert_eq!(STANDARD.encode(proof), "dHzbZapWIk4jUhN+Ute9ytag9zjfMHgsqmmiz7AndVQ=");
        let server = sign(&sign(&salted, b"Server Key"), said.as_bytes());
        assert_eq!(STANDARD.encode(server), "6rriTRBi23WpRR/wtup+mMhUZUn/dB5nLTJRsjl95G4=");
    }

    async fn run(client: Scram, server: &Scram) -> Result<String> {
        let (mut client, mut server) = (ClientMethod::start(&client), ServerMethod::start(server));
        let mut data = client.first()?;
        loop {
            match server.step(data).await? {
                Step::Continue(challenge) => data = client.next(challenge).await?,
                Step::Done { user, data } => return client.finish(data).map(|()| user),
            }
        }
    }

    #[tokio::test]
    async fn only_the_right_password_gets_in() {
        let server = Scram::users([("ann,=x", "secret"), ("bob", "other")]);
        assert_eq!(run(Scram::login("ann,=x", "secret"), &server).await.unwrap(), "ann,=x");
        assert!(run(Scram::login("ann,=x", "other"), &server).await.is_err());
        assert!(run(Scram::login("nobody", "secret"), &server).await.is_err());
    }
}
