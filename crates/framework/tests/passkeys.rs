//! Passkeys: adding, logging in, and everything that must be refused.

use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use base64::Engine;
use chyabrung::prelude::*;
use chyabrung_testing::{travel, TestClient};
use p256::ecdsa::{signature::Signer, Signature, SigningKey};
use serde_json::Value as Json_;
use sha2::{Digest, Sha256};

#[path = "../../cli/assets/migrations/passkeys.rs"]
mod migration;

const HERE: &str = "http://localhost";

#[model]
struct Member {
    id: i64,
    role: String,
}

/// A device with one passkey, that can also lie.
struct Device {
    key: SigningKey,
    id: Vec<u8>,
    handle: String,
    origin: &'static str,
    domain: &'static str,
    verified: bool,
    counter: u32,
}

impl Device {
    fn new(n: u8) -> Self {
        let key = SigningKey::from_slice(&[n; 32]).unwrap();
        Device { key, id: vec![n; 16], handle: String::new(), origin: HERE, domain: "localhost", verified: true, counter: 0 }
    }

    fn client_data(&self, kind: &str, options: &Json_) -> Vec<u8> {
        json!({ "type": kind, "challenge": options["publicKey"]["challenge"], "origin": self.origin, "crossOrigin": false }).to_string().into_bytes()
    }

    fn data(&self, flags: u8) -> Vec<u8> {
        let mut out = Sha256::digest(self.domain).to_vec();
        out.push(flags | 1 | if self.verified { 4 } else { 0 });
        out.extend(self.counter.to_be_bytes());
        out
    }

    fn add(&mut self, options: &Json_) -> Json_ {
        self.handle = options["publicKey"]["user"]["id"].as_str().unwrap().to_string();
        let mut data = self.data(0x40);
        data.extend([0; 16]);
        data.extend((self.id.len() as u16).to_be_bytes());
        data.extend(&self.id);
        let point = self.key.verifying_key().to_sec1_point(false);
        // The key in CBOR: {1: 2, 3: -7, -1: 1, -2: x, -3: y}
        data.extend([0xa5, 1, 2, 3, 0x26, 0x20, 1, 0x21, 0x58, 32]);
        data.extend(point.x().unwrap());
        data.extend([0x22, 0x58, 32]);
        data.extend(point.y().unwrap());
        // {"fmt": "none", "attStmt": {}, "authData": data}
        let mut object = b"\xa3\x63fmt\x64none\x67attStmt\xa0\x68authData\x58".to_vec();
        object.push(data.len() as u8);
        object.extend(data);
        self.answer(json!({ "clientDataJSON": B64.encode(self.client_data("webauthn.create", options)), "attestationObject": B64.encode(object) }))
    }

    fn log_in(&mut self, options: &Json_) -> Json_ {
        self.counter += 1;
        let (client, data) = (self.client_data("webauthn.get", options), self.data(0));
        let signed = [data.as_slice(), Sha256::digest(&client).as_slice()].concat();
        let signature: Signature = self.key.sign(&signed);
        self.answer(json!({
            "clientDataJSON": B64.encode(client),
            "authenticatorData": B64.encode(data),
            "signature": B64.encode(signature.to_der()),
            "userHandle": self.handle,
        }))
    }

    fn answer(&self, response: Json_) -> Json_ {
        let id = B64.encode(&self.id);
        json!({ "id": id, "rawId": id, "type": "public-key", "response": response })
    }
}

async fn tables(db: Db) -> Db {
    let mut schema = Schema::new(db.dialect());
    migration::down(&mut schema);
    migration::up(&mut schema);
    for sql in schema.statements() {
        db.execute_script(sql).await.unwrap();
    }
    db
}

async fn db() -> Db {
    tables(Db::memory().await.unwrap()).await
}

async fn added(user: i64, n: u8) -> Device {
    let mut device = Device::new(n);
    let options = Passkey::setup(user, "ann@example.com").await.unwrap();
    Passkey::confirm(user, "My laptop", &device.add(&options)).await.unwrap();
    device
}

fn status<T: std::fmt::Debug>(result: Result<T>) -> u16 {
    result.unwrap_err().status().as_u16()
}

async fn scenario(db: Db) {
    tables(db)
        .await
        .scope(async {
            let mut laptop = Device::new(1);
            let options = Passkey::setup(1, "ann@example.com").await.unwrap();
            assert_eq!(options["publicKey"]["rp"]["id"], "localhost");
            assert_eq!(options["publicKey"]["authenticatorSelection"]["residentKey"], "required");
            assert_eq!(options["publicKey"]["authenticatorSelection"]["userVerification"], "required");
            let made = Passkey::confirm(1, " My laptop ", &laptop.add(&options)).await.unwrap();
            assert_eq!((made.name.as_str(), made.last_used_at), ("My laptop", None));

            let options = Passkey::challenge().await.unwrap();
            assert!(options.get("mediation").is_none());
            let answer = laptop.log_in(&options);
            assert_eq!(Passkey::verify(&answer).await.unwrap(), "1");
            assert!(Passkey::list(1).await.unwrap()[0].last_used_at.is_some());
            assert_eq!(status(Passkey::verify(&answer).await), 422, "an answer works once");

            // The answer of a form is text.
            let text = laptop.log_in(&Passkey::challenge().await.unwrap()).to_string();
            assert_eq!(Passkey::verify(&text).await.unwrap(), "1");

            // A second device keeps the same handle and knows about the first.
            let options = Passkey::setup(1, "ann@example.com").await.unwrap();
            assert_eq!(options["publicKey"]["user"]["id"], laptop.handle.as_str());
            assert_eq!(options["publicKey"]["excludeCredentials"][0]["id"], B64.encode(&laptop.id));
            Passkey::confirm(1, "Phone", &Device::new(2).add(&options)).await.unwrap();
            assert_eq!(Passkey::list(1).await.unwrap().iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Phone", "My laptop"]);

            assert_eq!(status(Passkey::remove(2, made.id).await), 404, "someone else's");
            Passkey::remove(1, made.id).await.unwrap();
            assert_eq!(status(Passkey::verify(&laptop.log_in(&Passkey::challenge().await.unwrap())).await), 422, "removed");
            assert_eq!(Passkey::remove_all(1).await.unwrap(), 1);
        })
        .await;
}

#[chyabrung::test]
async fn sqlite() {
    scenario(Db::memory().await.unwrap()).await;
}

#[chyabrung::test]
async fn postgres() {
    let Ok(url) = std::env::var("CHY_TEST_POSTGRES_URL") else { return };
    scenario(Db::connect(&url).await.unwrap()).await;
}

#[chyabrung::test]
async fn mysql() {
    let Ok(url) = std::env::var("CHY_TEST_MYSQL_URL") else { return };
    scenario(Db::connect(&url).await.unwrap()).await;
}

#[chyabrung::test]
async fn refuses_wrong_logins() {
    db().await
        .scope(async {
            let mut ann = added(1, 1).await;
            let mut bob = added(2, 2).await;

            type Change = fn(&mut Device);
            let changes: [(&str, Change); 5] = [
                ("another site", |d| d.origin = "https://evil.example"),
                ("another domain", |d| d.domain = "evil.example"),
                ("no finger, face or PIN", |d| d.verified = false),
                ("another key", |d| d.key = SigningKey::from_slice(&[9; 32]).unwrap()),
                ("an unknown passkey", |d| d.id = vec![9; 16]),
            ];
            for (what, change) in changes {
                let mut device = Device { key: ann.key.clone(), id: ann.id.clone(), handle: ann.handle.clone(), ..Device::new(1) };
                change(&mut device);
                assert_eq!(status(Passkey::verify(&device.log_in(&Passkey::challenge().await.unwrap())).await), 422, "{what}");
            }

            let handle = std::mem::replace(&mut bob.handle, ann.handle.clone());
            assert_eq!(status(Passkey::verify(&bob.log_in(&Passkey::challenge().await.unwrap())).await), 422, "the account of someone else");
            bob.handle = handle;
            assert_eq!(Passkey::verify(&bob.log_in(&Passkey::challenge().await.unwrap())).await.unwrap(), "2");

            // A copied device shows by its counter.
            ann.counter = 10;
            Passkey::verify(&ann.log_in(&Passkey::challenge().await.unwrap())).await.unwrap();
            ann.counter = 3;
            assert_eq!(status(Passkey::verify(&ann.log_in(&Passkey::challenge().await.unwrap())).await), 422, "an old counter");
            ann.counter = 20;

            let options = Passkey::challenge().await.unwrap();
            travel(6.minutes());
            assert_eq!(status(Passkey::verify(&ann.log_in(&options)).await), 422, "too late");
            let made_up = json!({ "publicKey": { "challenge": B64.encode([7; 32]) } });
            assert_eq!(status(Passkey::verify(&ann.log_in(&made_up)).await), 422, "a challenge we never made");
            for broken in ["", "{}", "null", "not json"] {
                assert_eq!(status(Passkey::verify(broken).await), 422, "{broken}");
            }
            Passkey::challenge().await.unwrap();
            let kept = Db::current().unwrap().table("passkey_challenges").count().await.unwrap();
            assert_eq!(kept, 1, "old challenges are removed");
        })
        .await;
}

#[chyabrung::test]
async fn one_answer_logs_in_only_one_of_many_requests() {
    db().await
        .scope(async {
            let answer = added(1, 1).await.log_in(&Passkey::challenge().await.unwrap());
            let results = chyabrung::futures_util::future::join_all((0..4).map(|_| Passkey::verify(&answer))).await;
            assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
        })
        .await;
}

#[chyabrung::test]
async fn refuses_wrong_additions() {
    db().await
        .scope(async {
            let mut device = Device::new(1);
            let options = Passkey::setup(1, "ann").await.unwrap();
            assert_eq!(status(Passkey::confirm(2, "x", &device.add(&options)).await), 422, "started by someone else");
            assert_eq!(status(Passkey::confirm(1, " ", &device.add(&options)).await), 422, "no name");
            let login = Passkey::challenge().await.unwrap();
            let mixed = json!({ "publicKey": { "challenge": login["publicKey"]["challenge"], "user": options["publicKey"]["user"] } });
            assert_eq!(status(Passkey::confirm(1, "x", &device.add(&mixed)).await), 422, "a challenge for logging in");
            device.verified = false;
            assert_eq!(status(Passkey::confirm(1, "x", &device.add(&options)).await), 422, "no finger, face or PIN");
            assert!(Passkey::list(1).await.unwrap().is_empty());

            added(1, 1).await;
            let options = Passkey::setup(2, "bob").await.unwrap();
            assert_eq!(status(Passkey::confirm(2, "x", &Device::new(1).add(&options)).await), 422, "it belongs to someone else");
            assert_eq!(Passkey::list(1).await.unwrap().len(), 1);
        })
        .await;
}

#[chyabrung::test]
async fn loads_the_user_and_refuses_an_account_that_is_gone() {
    let db = db().await;
    let mut schema = Schema::new(db.dialect());
    schema.create("members", |table| {
        table.id();
        table.string("role");
    });
    for sql in schema.statements() {
        db.execute_script(sql).await.unwrap();
    }
    db.scope(async {
        let member = Member::create(&json!({ "role": "admin" })).await.unwrap();
        let mut device = added(member.id, 1).await;
        let user: Member = Passkey::user(&device.log_in(&Passkey::challenge().await.unwrap())).await.unwrap();
        assert_eq!(user.role, "admin");
        member.delete().await.unwrap();
        assert_eq!(status(Passkey::user::<Member>(&device.log_in(&Passkey::challenge().await.unwrap())).await), 422);
    })
    .await;
}

#[chyabrung::test]
async fn an_ip_address_says_what_to_open() {
    let app = App::bare().state(db().await).routes(|route| {
        route.post("/options", || async { Passkey::challenge().await.map(Json) });
    });
    let c = TestClient::new(app);
    c.post("/options").header("host", "localhost:2007").send().await.assert_ok().assert_json_path("publicKey.rpId", "localhost");
    c.post("/options").header("host", "127.0.0.1:2007").send().await.assert_status(400).assert_see("http://localhost:2007");
}
