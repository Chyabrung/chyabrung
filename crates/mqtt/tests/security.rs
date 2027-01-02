//! Certificates, web sockets, tokens, and clients that do not play fair.

use chyabrung_mqtt::*;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

type Result<T = ()> = chyabrung_core::Result<T>;

async fn works(client: &Client) -> Result {
    let mut messages = client.subscribe("a/b").await?;
    client.publish("a/b", "hello").await?;
    let got = tokio::time::timeout(Duration::from_secs(5), messages.next()).await.expect("a message").unwrap();
    assert_eq!(got.text()?, "hello");
    Ok(())
}

fn status(result: Result<Client>) -> u16 {
    result.expect_err("it must not connect").status().as_u16()
}

struct Papers {
    folder: tempfile::TempDir,
    ca: rcgen::CertifiedIssuer<'static, rcgen::KeyPair>,
}

impl Papers {
    fn new() -> Self {
        let mut params = rcgen::CertificateParams::default();
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        params.key_usages = vec![rcgen::KeyUsagePurpose::KeyCertSign, rcgen::KeyUsagePurpose::CrlSign];
        let ca = rcgen::CertifiedIssuer::self_signed(params, rcgen::KeyPair::generate().unwrap()).unwrap();
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("ca.pem"), ca.pem()).unwrap();
        Self { folder, ca }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    /// Certificate and key for a name, with this serial number.
    fn issue(&self, name: &str, serial: u64) -> Tls {
        let mut params = rcgen::CertificateParams::new(vec![name.to_string()]).unwrap();
        params.distinguished_name.push(rcgen::DnType::CommonName, name);
        params.serial_number = Some(serial.into());
        params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth, rcgen::ExtendedKeyUsagePurpose::ClientAuth];
        params.use_authority_key_identifier_extension = true;
        let key = rcgen::KeyPair::generate().unwrap();
        let certificate = params.signed_by(&key, &self.ca).unwrap();
        let (c, k) = (self.path(&format!("{name}.pem")), self.path(&format!("{name}.key")));
        std::fs::write(&c, certificate.pem()).unwrap();
        std::fs::write(&k, key.serialize_pem()).unwrap();
        Tls::new().certificate(c, k)
    }

    fn revoke(&self, serial: u64) -> PathBuf {
        let day = |year| rcgen::date_time_ymd(year, 1, 1);
        let params = rcgen::CertificateRevocationListParams {
            this_update: day(2020),
            next_update: day(2090),
            crl_number: 1u64.into(),
            issuing_distribution_point: None,
            revoked_certs: vec![rcgen::RevokedCertParams {
                serial_number: serial.into(),
                revocation_time: day(2021),
                reason_code: None,
                invalidity_date: None,
            }],
            key_identifier_method: rcgen::KeyIdMethod::Sha256,
        };
        let path = self.path("revoked.pem");
        std::fs::write(&path, params.signed_by(&self.ca).unwrap().pem().unwrap()).unwrap();
        path
    }
}

fn local(addresses: &[SocketAddr], at: usize, scheme: &str) -> String {
    format!("{scheme}://localhost:{}", addresses[at].port())
}

#[tokio::test]
async fn encrypted_connections() -> Result {
    let papers = Papers::new();
    let server = papers.issue("localhost", 1);
    let broker = Broker::new().listen_tls("127.0.0.1:0", server.clone()).listen_web_tls("127.0.0.1:0", server).start().await?;
    for (at, scheme) in [(0, "mqtts"), (1, "wss")] {
        let url = local(broker.addresses(), at, scheme);
        works(&Client::options(&url).tls(Tls::new().trust(papers.path("ca.pem"))).connect().await?).await?;
        // Nobody vouches for this server, and it is not the one that was asked for.
        assert_eq!(status(Client::connect(&url).await), 503, "{scheme}");
        let other = url.replace("localhost", "127.0.0.1");
        assert_eq!(status(Client::options(&other).tls(Tls::new().trust(papers.path("ca.pem"))).connect().await), 503, "{scheme}");
    }
    // A client that forgets the encryption gets an error, not silence.
    let plain = Client::options(&local(broker.addresses(), 0, "mqtt")).timeout(Duration::from_secs(5)).connect().await;
    assert_eq!(status(plain), 503);
    Ok(())
}

struct ByCertificate;

#[async_trait::async_trait]
impl Login for ByCertificate {
    async fn login(&self, visitor: &Visitor) -> Result<Account> {
        let Some(certificate) = &visitor.certificate else {
            return Err(chyabrung_core::Error::unauthorized("show a certificate"));
        };
        Ok(Account::new(certificate.name.clone()).topics("{user}/#"))
    }
}

#[tokio::test]
async fn client_certificates() -> Result {
    let papers = Papers::new();
    let (lamp, stolen) = (papers.issue("lamp", 7), papers.issue("stolen", 8));
    let strangers = Papers::new();
    let stranger = strangers.issue("lamp", 7);
    let server = papers.issue("localhost", 1).client_ca(papers.path("ca.pem")).revoked(papers.revoke(8));
    let broker = Broker::new().listen_tls("127.0.0.1:0", server.clone()).login(ByCertificate).start().await?;
    let url = local(broker.addresses(), 0, "mqtts");
    let connect = |tls: Tls| Client::options(&url).tls(tls.trust(papers.path("ca.pem"))).connect();
    let client = connect(lamp).await?;
    assert_eq!(broker.clients()[0].user, "lamp");
    client.publish("lamp/on", true).await?;
    assert_eq!(client.publish("other/on", true).await.unwrap_err().status().as_u16(), 403);
    for (who, tls) in [("revoked", stolen), ("none", Tls::new()), ("stranger", stranger)] {
        assert_eq!(status(connect(tls).await), 503, "{who}");
    }
    // With the optional setting, the login decides about those without one.
    let broker = Broker::new().listen_tls("127.0.0.1:0", server.client_certificate_optional()).login(ByCertificate).start().await?;
    let url = local(broker.addresses(), 0, "mqtts");
    let none = Client::options(&url).tls(Tls::new().trust(papers.path("ca.pem"))).connect().await;
    assert_eq!(status(none), 401);
    Ok(())
}

#[tokio::test]
async fn web_sockets_and_the_pages_that_open_them() -> Result {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let broker = Broker::new().listen_web("127.0.0.1:0").allow_origin("https://app.example.com").start().await?;
    let address = broker.addresses()[0];
    works(&Client::connect(&format!("ws://{address}/mqtt")).await?).await?;
    let open = |origin: Option<String>, protocol: Option<&'static str>| async move {
        let mut request = format!("ws://{address}/mqtt").into_client_request().unwrap();
        if let Some(origin) = origin {
            request.headers_mut().insert("origin", origin.parse().unwrap());
        }
        if let Some(protocol) = protocol {
            request.headers_mut().insert("sec-websocket-protocol", protocol.parse().unwrap());
        }
        match tokio_tungstenite::connect_async(request).await {
            Ok(_) => 101,
            Err(tokio_tungstenite::tungstenite::Error::Http(res)) => res.status().as_u16(),
            Err(e) => panic!("{e}"),
        }
    };
    assert_eq!(open(Some("https://app.example.com".into()), Some("mqtt")).await, 101);
    assert_eq!(open(Some(format!("http://{address}")), Some("mqtt")).await, 101);
    assert_eq!(open(Some("https://evil.example".into()), Some("mqtt")).await, 403);
    assert_eq!(open(Some("null".into()), Some("mqtt")).await, 403);
    assert_eq!(open(None, Some("graphql")).await, 400);
    Ok(())
}

#[cfg(feature = "auth")]
#[tokio::test]
async fn json_web_tokens() -> Result {
    use chyabrung_auth::{Identity, Jwt};
    let jwt = Jwt::new("0123456789abcdef0123456789abcdef")?;
    let login = JwtLogin::new(Jwt::new("0123456789abcdef0123456789abcdef")?, |who: Identity| Account::new(who.id).topics("users/{user}/#"));
    let broker = Broker::new().listen("127.0.0.1:0").login(login).start().await?;
    let url = format!("mqtt://{}", broker.addresses()[0]);
    let token = |sub: &str, seconds: i64| {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
        jwt.issue(&serde_json::json!({ "sub": sub, "id": sub, "roles": [], "exp": now + seconds }))
    };
    let connect = |token: String| Client::options(&url).login("token", token).connect();
    let client = connect(token("7", 600)?).await?;
    client.publish("users/7/x", 1).await?;
    assert_eq!(client.publish("users/8/x", 1).await.unwrap_err().status().as_u16(), 403);
    assert_eq!(status(connect(token("7", -600)?).await), 401);
    let other = Jwt::new("ffffffffffffffffffffffffffffffff")?.issue(&serde_json::json!({ "sub": "7", "id": "7", "roles": [] }))?;
    assert_eq!(status(connect(other).await), 401);
    assert_eq!(status(connect("nonsense".into()).await), 401);
    Ok(())
}

/// A web server that gives the same answer to everybody who knows its secret.
async fn introspection() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/introspect", listener.local_addr().unwrap());
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            tokio::spawn(async move {
                let mut text = String::new();
                while !text.contains("token=") || !text.contains("client_secret=") {
                    let mut part = [0; 2048];
                    let n = stream.read(&mut part).await.unwrap();
                    if n == 0 {
                        return;
                    }
                    text += &String::from_utf8_lossy(&part[..n]);
                }
                let body = match text.contains("token=good") && text.contains("client_secret=hush") {
                    true => r#"{"active":true,"sub":"ann"}"#,
                    false => r#"{"active":false}"#,
                };
                let head = format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", body.len());
                stream.write_all((head + body).as_bytes()).await.unwrap();
            });
        }
    });
    url
}

#[tokio::test]
async fn oauth_tokens() -> Result {
    let account = |token: &serde_json::Value| Ok(Account::new(token["sub"].as_str().unwrap_or_default()).topics("{user}/#"));
    let login = OAuthLogin::new(introspection().await, "broker", "hush", account);
    let broker = Broker::new().listen("127.0.0.1:0").login(login).start().await?;
    let url = format!("mqtt://{}", broker.addresses()[0]);
    let connect = |token: &str| Client::options(&url).login("oauth", token).connect();
    connect("good").await?.publish("ann/x", 1).await?;
    assert_eq!(status(connect("bad").await), 401);
    // A login server that is away lets nobody in.
    let login = OAuthLogin::new("http://127.0.0.1:9/", "broker", "hush", account);
    let broker = Broker::new().listen("127.0.0.1:0").login(login).start().await?;
    assert!(status(Client::options(&format!("mqtt://{}", broker.addresses()[0])).login("oauth", "good").connect().await) >= 401);
    Ok(())
}

// ---- raw bytes ------------------------------------------------------------

async fn raw(address: SocketAddr, bytes: &[u8]) -> Vec<u8> {
    let mut stream = TcpStream::connect(address).await.unwrap();
    let _ = stream.write_all(bytes).await;
    let mut answer = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(40), stream.read_to_end(&mut answer)).await.expect("the broker closes the connection");
    answer
}

fn hello(id: &str) -> Vec<u8> {
    let mut body = vec![0, 4, b'M', b'Q', b'T', b'T', 5, 2, 0, 60, 0, 0, id.len() as u8];
    body.extend(id.as_bytes());
    let mut all = vec![0x10, body.len() as u8];
    all.extend(body);
    all
}

#[tokio::test]
async fn broken_clients_are_cut_off() -> Result {
    let broker = Broker::new().listen("127.0.0.1:0").max_packet_size(10_000).start().await?;
    let address = broker.addresses()[0];
    let after = |more: &[u8]| [hello("x").as_slice(), more].concat();
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("http", b"GET / HTTP/1.1\r\n\r\n".to_vec()),
        ("silence", vec![]),
        ("no connect", vec![0xC0, 0]),
        ("a huge length", vec![0x10, 0xFF, 0xFF, 0xFF, 0x7F]),
        ("a length without an end", vec![0x10, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]),
        ("connect twice", after(&hello("y"))),
        ("too large", after(&[0x30, 0xFF, 0xFF, 0x03])),
        ("a wildcard topic", after(&[0x30, 5, 0, 1, b'#', 0, 1])),
        ("QoS 3", after(&[0x36, 6, 0, 1, b'a', 0, 1, 0])),
        ("a server packet", after(&[0x20, 3, 0, 0, 0])),
        ("an empty subscription", after(&[0x82, 3, 0, 1, 0])),
        ("an unknown alias", after(&[0x30, 6, 0, 0, 3, 0x23, 0, 9])),
    ];
    let all = cases.iter().map(|(name, bytes)| async move {
        let answer = raw(address, bytes).await;
        assert!(answer.len() < 200, "{name}: {answer:?}");
    });
    futures_util::future::join_all(all).await;
    // The broker is still there.
    works(&Client::connect(&format!("mqtt://{address}")).await?).await?;
    assert_eq!(broker.stats().clients, 1);
    Ok(())
}

#[tokio::test]
async fn guessing_and_hammering() -> Result {
    let broker = Broker::new().listen("127.0.0.1:0").account(Account::new("ann").password("right").full_access());
    let broker = broker.lock_out(3, Duration::from_secs(60)).start().await?;
    let url = format!("mqtt://{}", broker.addresses()[0]);
    let connect = |password: &str| Client::options(&url).login("ann", password).connect();
    connect("right").await?;
    for _ in 0..3 {
        assert_eq!(status(connect("wrong").await), 401);
    }
    assert!(connect("right").await.is_err(), "the address is locked out");

    let broker = Broker::new().listen("127.0.0.1:0").connections_per_minute(3).start().await?;
    let url = format!("mqtt://{}", broker.addresses()[0]);
    for _ in 0..3 {
        Client::connect(&url).await?;
    }
    assert!(Client::connect(&url).await.is_err());

    // A client that sends too fast is slowed down, and loses nothing.
    let broker = Broker::new().listen("127.0.0.1:0").messages_per_second(50).start().await?;
    let client = Client::connect(&format!("mqtt://{}", broker.addresses()[0])).await?;
    let started = std::time::Instant::now();
    futures_util::future::try_join_all((0..150).map(|n| std::future::IntoFuture::into_future(client.publish("x", n)))).await?;
    assert!(started.elapsed() > Duration::from_millis(900), "{:?}", started.elapsed());
    assert_eq!(broker.stats().received, 150);
    Ok(())
}

#[tokio::test]
async fn the_address_behind_a_proxy() -> Result {
    let broker = Broker::new().listen("127.0.0.1:0").behind_proxy(["127.0.0.1"]).block_ips(["203.0.113.9"]).start().await?;
    let address = broker.addresses()[0];
    let connect = |line: &'static str| async move {
        let mut stream = TcpStream::connect(address).await.unwrap();
        let _ = stream.write_all(&[line.as_bytes(), &hello("x")].concat()).await;
        let mut head = [0; 2];
        let answer = tokio::time::timeout(Duration::from_secs(20), stream.read_exact(&mut head)).await.unwrap();
        (answer.is_ok() && head[0] == 0x20).then_some(stream)
    };
    let open = connect("PROXY TCP4 198.51.100.7 10.0.0.1 5000 1883\r\n").await;
    assert!(open.is_some());
    assert_eq!(broker.clients()[0].ip.to_string(), "198.51.100.7");
    assert!(connect("PROXY TCP4 203.0.113.9 10.0.0.1 5000 1883\r\n").await.is_none());
    assert!(connect("").await.is_none(), "a proxy has to say who it is");
    // Whoever is no proxy can't pretend to be somebody else.
    let broker = Broker::new().listen("127.0.0.1:0").start().await?;
    let answer = raw(broker.addresses()[0], &[b"PROXY TCP4 1.2.3.4 10.0.0.1 1 2\r\n".as_slice(), &hello("x")].concat()).await;
    assert!(answer.first() != Some(&0x20));
    Ok(())
}

#[test]
fn files_that_are_not_there_are_named() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let tls = Tls::new().certificate("no-such.pem", "no-such.key");
    let error = runtime.block_on(Broker::new().listen_tls("127.0.0.1:0", tls).start()).unwrap_err();
    assert!(error.message().contains("no-such"), "{}", error.message());
}
