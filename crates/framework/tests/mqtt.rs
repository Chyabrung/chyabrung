//! What `docs/mqtt*.md` show.

use chyabrung::auth::Jwt;
use chyabrung::mqtt::*;
use chyabrung::prelude::*;

fn topics(mqtt: &mut Topics) {
    mqtt.on("home/{room}/temperature", measured);
    mqtt.refresh("home/+/temperature", "temperatures");
    mqtt.forward("alarm/#", "https://example.com/hooks/alarm").header("authorization", "Bearer abc");
    mqtt.on("home/{room}/heat", measured).only(|message| message.json::<f64>().is_ok_and(|degrees| degrees > 30.0));
    mqtt.on("old/{id}/status", measured).map(|mut message| {
        message.data = message.data.to_ascii_lowercase().into();
        Some(message)
    });
    mqtt.on("orders/{id}", measured).qos(2).group("printers");
}

async fn measured(Path(room): Path<String>, Json(degrees): Json<f64>) -> Result<()> {
    mqtt::publish(format!("seen/{room}"), degrees).await?;
    Ok(())
}

async fn events() -> Result<Sse> {
    mqtt::sse("home/+/temperature").await
}

async fn socket(ws: WebSocketUpgrade) -> Result<Response> {
    mqtt::socket(ws, "home/+/temperature").await
}

#[allow(dead_code)]
async fn client_page(url: &str) -> Result<()> {
    let client = Client::connect(url).await?;
    client.publish("home/lamp", "on").qos(2).retain().expires(1.hours()).property("sent-by", "app").await?;
    client.publish("home/lamp", data! { on: true, color: "red" }).later()?;
    let mut messages = client.subscribe("home/+").qos(2).no_local().retained(RetainHandling::Never).await?;
    while let Some((message, receipt)) = messages.next_with_receipt().await {
        client.answer(&message, data! { on: true }).await?;
        drop(receipt);
    }
    let answer = client.ask("lamps/kitchen/status", "").timeout(3.seconds()).await?;
    println!("{}", answer.text()?);
    let options = Client::options("mqtt://one.example.com,two.example.com").backoff(1.seconds(), 1.minutes()).offline_buffer(5000);
    let options = options.client_id("kitchen-display").keep_session(1.days());
    options.last_will(LastWill::new("devices/lamp/online", false).retain().delay(10.seconds())).connect().await?;
    let _ = Client::options("mqtts://broker.local").tls(Tls::new().trust("ca.pem").certificate("lamp.pem", "lamp.key"));
    let token = ClientCredentials::new("https://login.example.com/token", "my-app", "secret");
    let _ = Client::options("mqtts://broker.example.com").login_with(move || token.login());
    let _ = Client::options("mqtts://broker.example.com").method(Scram::login("ann", "secret"));
    Ok(())
}

#[allow(dead_code)]
fn broker_page(secret: String) -> Result<Broker> {
    let broker = Broker::new()
        .login(|visitor: Visitor| async move { Ok(Account::new(visitor.token()?).topics("devices/{user}/#")) })
        .login(JwtLogin::new(Jwt::from_env()?, |who| Account::new(who.id).topics("users/{user}/#")))
        .login(OAuthLogin::new("https://login.example.com", "id", "secret", |token| {
            Ok(Account::new(token["sub"].as_str().unwrap_or_default()).topics("users/{user}/#"))
        }))
        .method(Scram::users([("ann", "secret")]), |user, _| Ok(Account::new(user).topics("home/#")))
        .account(Account::new("ann").password("secret").publish("home/{client}/#").subscribe("home/#").deny("home/safe/#"))
        .listen_tls("0.0.0.0:8883", Tls::new().certificate("broker.pem", "broker.key").client_ca("devices-ca.pem").revoked("revoked.pem"))
        .listen_web("0.0.0.0:8083")
        .allow_origin("https://other.example.com")
        .max_clients(50_000)
        .max_clients_per_account(5)
        .max_packet_size(1000)
        .messages_per_second(100)
        .lock_out(5, 1.hours())
        .connections_per_minute(60)
        .max_session(1.days())
        .allow_ips(["10.0.0.0/8", "192.168.1.7"])
        .block_ips(["10.6.6.6"])
        .behind_proxy(["10.0.0.1"])
        .on_event(|event| tracing::info!("{event:?}"))
        .rule(|client, _action, topic| !topic.starts_with("private/") || client.user == "admin")
        .filter(|_client, message| (message.data.len() < 1000).then_some(message));
    let cluster = Cluster::new("mqtt-1", "10.0.0.1:7883", secret).peer("10.0.0.2:7883").balance("mqtt-1.example.com:1883");
    let cloud = Client::options("mqtts://house-7:secret@mqtt.example.com").client_id("house-7").keep_session(1.days());
    let bridge = Bridge::new(cloud).send("home/#").receive("commands/#").prefix("houses/7/");
    Ok(broker.store("storage/mqtt").cluster(cluster).bridge(bridge))
}

#[tokio::test(flavor = "multi_thread")]
async fn an_app_with_its_own_broker() -> Result<()> {
    let broker = Broker::new().listen("127.0.0.1:0").start().await?;
    let app = App::new()
        .routes(|route| {
            route.get("/events", events);
            route.get("/socket", socket);
            route.get("/mqtt", mqtt::websocket);
        })
        .mqtt(Mqtt::new(topics).broker(&broker).tries(5, 2.seconds()).at_once(200));
    tokio::spawn(async move { app.try_listen("127.0.0.1:0").await.unwrap() });
    // Six handlers, and two of them for the same topics.
    let listening = async {
        while broker.stats().subscriptions < 5 {
            tokio::time::sleep(10.milliseconds()).await;
        }
    };
    tokio::time::timeout(5.seconds(), listening).await.expect("the app listens");
    let device = Client::connect(&format!("mqtt://{}", broker.addresses()[0])).await?;
    let mut seen = device.subscribe("seen/+").await?;
    device.publish("home/kitchen/temperature", 21.5).await?;
    let message = tokio::time::timeout(5.seconds(), seen.next()).await.unwrap().unwrap();
    assert_eq!((message.topic.as_str(), message.text()?), ("seen/kitchen", "21.5"));
    broker.publish("home/lamp", "on", false)?;
    assert!(broker.retained("home/lamp").is_none() && !broker.disconnect("nobody") && !broker.clients().is_empty());
    Ok(())
}
