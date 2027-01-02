//! MQTT in an app.

use chyabrung_core::prelude::*;
use chyabrung_mqtt::{self as mqtt, Broker, Client, Message, Mqtt, MqttApp, RunningBroker, Topics};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

type Log = Arc<Mutex<Vec<String>>>;

async fn until(what: &str, done: impl Fn() -> bool) {
    for _ in 0..500 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("waited 5 seconds for: {what}");
}

fn port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

async fn start(app: App) -> String {
    let address = format!("127.0.0.1:{}", port());
    let to = address.clone();
    tokio::spawn(async move { app.try_listen(&to).await.unwrap() });
    for _ in 0..200 {
        if tokio::net::TcpStream::connect(&address).await.is_ok() {
            return address;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the app does not start");
}

async fn listening(broker: &RunningBroker, count: usize) {
    until("the app listens", || broker.stats().subscriptions >= count).await;
}

async fn measured(State(log): State<Log>, Path(room): Path<String>, Json(degrees): Json<f64>) {
    log.lock().unwrap().push(format!("{room} {degrees}"));
}

async fn command(State(log): State<Log>, message: Message, text: String) {
    log.lock().unwrap().push(format!("{}: {text}", message.topic));
}

#[derive(Clone, Default)]
struct Tries(Arc<AtomicU32>);

async fn shaky(State(tries): State<Tries>, State(log): State<Log>) -> Result<()> {
    if tries.0.fetch_add(1, Ordering::SeqCst) < 2 {
        return Err(Error::internal("not yet"));
    }
    log.lock().unwrap().push("worked at last".into());
    // Code anywhere in the app uses its connection.
    mqtt::publish("done", "yes").await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn handlers_get_what_they_ask_for() -> Result<()> {
    let broker = Broker::new().start().await?;
    let log = Log::default();
    let topics = |mqtt: &mut Topics| {
        mqtt.on("home/{room}/temperature", measured);
        mqtt.on("commands/{rest...}", command).qos(2).only(|m| m.data.len() < 5).map(|mut m| {
            m.data = m.data.to_ascii_uppercase().into();
            Some(m)
        });
        mqtt.on("shaky", shaky);
    };
    let mqtt = Mqtt::new(topics).broker(&broker).tries(5, Duration::from_millis(10));
    start(App::bare().state(log.clone()).state(Tries::default()).mqtt(mqtt)).await;
    listening(&broker, 3).await;
    let device = broker.client().await?;
    let mut done = device.subscribe("done").await?;
    device.publish("home/kitchen/temperature", 21.5).await?;
    device.publish("home/kitchen/temperature", "not a number").await?;
    device.publish("commands/a/b", "on").await?;
    device.publish("commands/a/b", "too long").await?;
    device.publish("shaky", "").await?;
    until("all arrived", || log.lock().unwrap().len() == 3).await;
    let mut seen = log.lock().unwrap().clone();
    seen.sort();
    assert_eq!(seen, ["commands/a/b: ON", "kitchen 21.5", "worked at last"]);
    let yes = tokio::time::timeout(Duration::from_secs(5), done.next()).await.unwrap().unwrap();
    assert_eq!(yes.text()?, "yes");
    Ok(())
}

/// The start of an answer that does not end.
async fn watch(address: &str, path: &str, want: &str) -> String {
    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
    stream.write_all(format!("GET {path} HTTP/1.1\r\nhost: {address}\r\n\r\n").as_bytes()).await.unwrap();
    let mut text = String::new();
    let read = async {
        while !text.contains(want) {
            let mut part = [0; 4096];
            let n = stream.read(&mut part).await.unwrap();
            assert!(n > 0, "it ended: {text}");
            text += &String::from_utf8_lossy(&part[..n]);
        }
    };
    tokio::time::timeout(Duration::from_secs(5), read).await.unwrap_or_else(|_| panic!("no {want}"));
    text
}

async fn socket(ws: chyabrung_ws::WebSocketUpgrade) -> Result<Response> {
    mqtt::socket(ws, "home/#").await
}

#[tokio::test(flavor = "multi_thread")]
async fn pages_see_what_happens() -> Result<()> {
    use futures_util::StreamExt;
    let broker = Broker::new().connections_per_minute(1).start().await?;
    let app = App::bare()
        .routes(|route| {
            route.get("/events", || async { mqtt::sse("home/#").await });
            route.get("/socket", socket);
            route.get("/live", || async { live::listen("rooms") });
            route.get("/mqtt", mqtt::websocket);
        })
        .mqtt(Mqtt::new(|mqtt| { mqtt.refresh("home/#", "rooms"); }).broker(&broker));
    let address = start(app).await;
    listening(&broker, 1).await;
    let device = broker.client().await?;
    device.publish("home/lamp", chyabrung_core::prelude::data! { on: true }).retain().await?;
    assert!(watch(&address, "/events", "\"on\":true").await.contains("home/lamp"));
    let (mut socket, _) = tokio_tungstenite::connect_async(format!("ws://{address}/socket")).await.unwrap();
    let text = loop {
        match tokio::time::timeout(Duration::from_secs(5), socket.next()).await.unwrap().unwrap().unwrap() {
            tokio_tungstenite::tungstenite::Message::Text(text) => break text.to_string(),
            _ => continue,
        }
    };
    assert!(text.contains("home/lamp") && text.contains("true"), "{text}");
    // The live page is told once for many messages.
    let to = address.clone();
    let live = tokio::spawn(async move { watch(&to, "/live", "refresh").await });
    for n in 0..30 {
        device.publish("home/lamp", n).await?;
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert!(live.await.unwrap().matches("refresh").count() < 5);
    // Browsers speak MQTT on the port of the app.
    let browser = Client::connect(&format!("ws://{address}/mqtt")).await?;
    let mut lamp = browser.subscribe("home/lamp").await?;
    assert_eq!(tokio::time::timeout(Duration::from_secs(5), lamp.next()).await.unwrap().unwrap().topic, "home/lamp");
    // The broker's rules count there too.
    assert!(Client::connect(&format!("ws://{address}/mqtt")).await.is_err());
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn messages_go_on_to_a_web_address() -> Result<()> {
    let log = Log::default();
    async fn hook(State(log): State<Log>, State(tries): State<Tries>, req: Request) -> Result<()> {
        if tries.0.fetch_add(1, Ordering::SeqCst) == 0 {
            return Err(Error::unavailable("later"));
        }
        let key = req.headers().get("x-key").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
        let body = req.into_body().to_bytes().await.map_err(|e| Error::internal(e.to_string()))?;
        log.lock().unwrap().push(format!("{key} {}", String::from_utf8_lossy(&body)));
        Ok(())
    }
    let hooks = start(App::bare().state(log.clone()).state(Tries::default()).routes(|route| { route.post("/hook", hook); })).await;
    let broker = Broker::new().start().await?;
    let to = format!("http://{hooks}/hook");
    let topics = move |mqtt: &mut Topics| { mqtt.forward("alarm/+", &to).header("x-key", "k"); };
    start(App::bare().mqtt(Mqtt::new(topics).broker(&broker).tries(3, Duration::from_millis(10)))).await;
    listening(&broker, 1).await;
    broker.client().await?.publish("alarm/fire", "help").await?;
    until("the hook heard it", || !log.lock().unwrap().is_empty()).await;
    let text = log.lock().unwrap()[0].clone();
    assert!(text.starts_with("k ") && text.contains("alarm/fire") && text.contains("help"), "{text}");
    Ok(())
}

#[tokio::test]
async fn mistakes_are_explained() {
    let bad = App::bare().mqtt(Mqtt::new(|mqtt| { mqtt.on("a/#/b", || async {}); }).url("mqtt://127.0.0.1:9"));
    assert!(bad.try_listen("127.0.0.1:0").await.unwrap_err().message().contains("a/#/b"));
    let broker = Broker::new().start().await.unwrap();
    let twice = App::bare().mqtt(Mqtt::new(|_| {}).broker(&broker)).mqtt(Mqtt::new(|_| {}).broker(&broker));
    assert!(twice.try_listen("127.0.0.1:0").await.unwrap_err().message().contains("two"));
}
