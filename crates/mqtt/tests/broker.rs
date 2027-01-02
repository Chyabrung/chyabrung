//! The client and the broker together.

use chyabrung_core::prelude::data;
use chyabrung_mqtt::*;
use std::future::IntoFuture;
use std::sync::{Arc, Mutex};
use std::time::Duration;

type Result<T = ()> = chyabrung_core::Result<T>;

const MOMENT: Duration = Duration::from_millis(300);

async fn broker(change: impl FnOnce(Broker) -> Broker) -> (RunningBroker, String) {
    let _ = tracing_subscriber::fmt().with_env_filter("chyabrung=debug").with_test_writer().try_init();
    let broker = change(Broker::new().listen("127.0.0.1:0")).start().await.unwrap();
    let url = format!("mqtt://{}", broker.addresses()[0]);
    (broker, url)
}

async fn next(messages: &mut Messages) -> Message {
    tokio::time::timeout(Duration::from_secs(5), messages.next()).await.expect("a message in 5 seconds").expect("the client is open")
}

async fn nothing(messages: &mut Messages) {
    if let Ok(Some(message)) = tokio::time::timeout(MOMENT, messages.next()).await {
        panic!("got a message that should not be there: {message:?}");
    }
}

async fn until(what: &str, done: impl Fn() -> bool) {
    for _ in 0..500 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("waited 5 seconds for: {what}");
}

/// What every server must do, in both versions.
async fn story(options: impl Fn() -> Options, five: bool) -> Result {
    let run = uuid::Uuid::new_v4().simple().to_string();
    let t = |name: &str| format!("{run}/{name}");
    let (a, b) = (options().connect().await?, options().connect().await?);
    let mut one = a.subscribe(t("home/+/temperature")).qos(2).await?;
    // A server may send a 3.1.1 client one copy for each subscription that fits.
    let other = options().connect().await?;
    let mut all = if five { &a } else { &other }.subscribe(t("home/#")).qos(1).await?;
    for qos in 0..3u8 {
        b.publish(t("home/kitchen/temperature"), format!("{qos}")).qos(qos).await?;
        let message = next(&mut one).await;
        assert_eq!((message.text()?, message.topic.as_str()), (format!("{qos}").as_str(), t("home/kitchen/temperature").as_str()));
        assert!(!message.retained);
        assert_eq!(next(&mut all).await.text()?, format!("{qos}"));
    }
    b.publish(t("home"), data! { on: true }).await?;
    assert_eq!(next(&mut all).await.json::<serde_json::Value>()?["on"], true);
    nothing(&mut one).await;

    // Retained.
    b.publish(t("state"), "old").retain().await?;
    b.publish(t("state"), "new").retain().await?;
    let mut state = a.subscribe(t("state")).await?;
    let kept = next(&mut state).await;
    assert_eq!((kept.text()?, kept.retained), ("new", true));
    b.publish(t("state"), "").retain().await?;
    assert_eq!(next(&mut state).await.data.len(), 0);
    let mut again = b.subscribe(t("state")).await?;
    nothing(&mut again).await;

    // Many, in order, and a large one.
    for n in 0..500 {
        b.publish(t("home/many/temperature"), n).later()?;
    }
    for n in 0..500 {
        assert_eq!(next(&mut one).await.text()?, n.to_string());
        assert_eq!(next(&mut all).await.text()?, n.to_string());
    }
    let big = vec![7u8; 700_000];
    b.publish(t("home/big"), big.clone()).await?;
    assert_eq!(next(&mut all).await.data, big);

    // Dropped subscriptions get nothing.
    drop(all);
    drop(one);
    tokio::time::sleep(MOMENT).await;

    if five {
        // Questions, user properties, and answers.
        let mut questions = a.subscribe(t("ask")).await?;
        let to = a.clone();
        let answering = tokio::spawn(async move {
            while let Some(question) = questions.next().await {
                let text = format!("{}{}", question.property("say").unwrap_or_default(), question.text().unwrap());
                to.answer(&question, text).await.unwrap();
            }
        });
        let asks = (0..20).map(|n| b.ask(t("ask"), n).property("say", "hi ").into_future());
        for (n, answer) in futures_util::future::join_all(asks).await.into_iter().enumerate() {
            assert_eq!(answer?.text()?, format!("hi {n}"));
        }
        answering.abort();

        // Shared subscriptions: each message goes to one.
        let mut first = a.subscribe(t("jobs")).group("workers").await?;
        let mut second = b.subscribe(t("jobs")).group("workers").await?;
        for n in 0..20 {
            b.publish(t("jobs"), n).await?;
        }
        let (mut x, mut y) = (0, 0);
        loop {
            tokio::select! {
                Some(_) = first.next() => x += 1,
                Some(_) = second.next() => y += 1,
                () = tokio::time::sleep(MOMENT) => break,
            }
        }
        assert_eq!(x + y, 20);
        assert!(x > 0 && y > 0, "{x} and {y}");

        // Overlapping subscriptions, and not one's own messages.
        let mut own = b.subscribe(t("echo")).no_local().await?;
        b.publish(t("echo"), "mine").await?;
        a.publish(t("echo"), "theirs").await?;
        assert_eq!(next(&mut own).await.text()?, "theirs");
        nothing(&mut own).await;

        // Expired messages do not arrive.
        b.publish(t("old"), "x").retain().expires(Duration::from_secs(1)).await?;
        tokio::time::sleep(Duration::from_millis(2100)).await;
        nothing(&mut a.subscribe(t("old")).await?).await;
    }
    a.disconnect().await;
    assert!(a.publish(t("x"), 1).await.is_err());
    Ok(())
}

#[tokio::test]
async fn version_5() -> Result {
    let (_broker, url) = broker(|b| b).await;
    story(|| Client::options(&url), true).await
}

#[tokio::test]
async fn version_3() -> Result {
    let (_broker, url) = broker(|b| b).await;
    story(|| Client::options(&url).version_3(), false).await
}

#[tokio::test]
async fn inside_the_program() -> Result {
    let broker = Broker::new().start().await?;
    story(|| broker.options(), true).await
}

#[tokio::test]
async fn with_a_store() -> Result {
    let folder = tempfile::tempdir()?;
    let (_broker, url) = broker(|b| b.store(folder.path())).await;
    story(|| Client::options(&url), true).await
}

/// `CHY_TEST_MQTT_URL=mqtt://127.0.0.1:1883`: the client with another broker.
#[tokio::test]
async fn another_broker() -> Result {
    let Ok(url) = std::env::var("CHY_TEST_MQTT_URL") else {
        println!("skipped: set CHY_TEST_MQTT_URL");
        return Ok(());
    };
    story(|| Client::options(&url), true).await?;
    story(|| Client::options(&url).version_3(), false).await
}

#[tokio::test]
async fn sessions_outlast_a_connection() -> Result {
    for five in [true, false] {
        let (broker, url) = broker(|b| b).await;
        let options = || {
            let options = Client::options(&url).client_id("lamp").keep_session(Duration::from_secs(60));
            if five { options } else { options.version_3() }
        };
        let lamp = options().connect().await?;
        let messages = lamp.subscribe("lamp/#").qos(2).await?;
        assert!(!lamp.ready().await?.session_present);
        // Gone without unsubscribing.
        std::mem::forget(messages);
        lamp.disconnect().await;
        until("the lamp is away", || broker.stats().clients == 0).await;
        let other = Client::connect(&url).await?;
        for qos in 0..3u8 {
            other.publish("lamp/x", qos).qos(qos).await?;
        }
        let lamp = options().connect().await?;
        assert!(lamp.ready().await?.session_present);
        let mut messages = lamp.subscribe("lamp/#").qos(2).retained(RetainHandling::Never).await?;
        // What came before the app listened again waited for it.
        other.publish("lamp/x", "after").await?;
        let mut all = Vec::new();
        while all.last().map(String::as_str) != Some("after") {
            all.push(next(&mut messages).await.text()?.to_string());
        }
        assert!(all.ends_with(&["1".into(), "2".into(), "after".into()]), "{all:?}");
    }
    Ok(())
}

#[tokio::test]
async fn the_client_comes_back_and_misses_nothing() -> Result {
    let folder = tempfile::tempdir()?;
    let (first, url) = broker(|b| b.store(folder.path())).await;
    let address = first.addresses()[0].to_string();
    let quick = |o: Options| o.backoff(Duration::from_millis(50), Duration::from_millis(200));
    let reader = quick(Client::options(&url)).client_id("reader").keep_session(Duration::from_secs(600)).connect().await?;
    let mut messages = reader.subscribe("news").qos(2).await?;
    let sender = quick(Client::options(&url)).connect().await?;
    sender.publish("news", "1").qos(2).await?;
    sender.publish("kept", "here").retain().await?;
    assert_eq!(next(&mut messages).await.text()?, "1");
    first.stop().await;
    until("the sender noticed", || !sender.is_connected()).await;
    for n in 2..50 {
        sender.publish("news", n).qos(if n % 2 == 0 { 2 } else { 1 }).later()?;
    }
    drop(first);
    let mut second = Err(chyabrung_core::Error::internal(""));
    for _ in 0..100 {
        second = Broker::new().listen(&address).store(folder.path()).start().await;
        if second.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let second = second?;
    for n in 2..50 {
        assert_eq!(next(&mut messages).await.text()?, n.to_string());
    }
    nothing(&mut messages).await;
    assert_eq!(second.retained("kept").unwrap().text()?, "here");
    assert!(reader.ready().await?.session_present, "the session came from the disk");
    Ok(())
}

#[tokio::test]
async fn a_message_is_confirmed_when_it_is_handled() -> Result {
    let (_broker, url) = broker(|b| b).await;
    let options = || Client::options(&url).client_id("worker").keep_session(Duration::from_secs(60)).receive_maximum(2);
    let worker = options().connect().await?;
    let mut jobs = worker.subscribe("jobs").await?;
    let sender = Client::connect(&url).await?;
    for n in 0..5 {
        sender.publish("jobs", n).await?;
    }
    let (one, two) = (jobs.next_with_receipt().await.unwrap(), jobs.next_with_receipt().await.unwrap());
    // Two are worked on: the third waits at the server.
    assert!(tokio::time::timeout(MOMENT, jobs.next_with_receipt()).await.is_err());
    drop(one);
    let (three, receipt) = jobs.next_with_receipt().await.unwrap();
    assert_eq!(three.text()?, "2");
    // The worker crashes: another connection gets what was not confirmed.
    let second = options().connect().await?;
    let mut again = second.subscribe("jobs").await?;
    let mut seen = Vec::new();
    while let Ok(Some(m)) = tokio::time::timeout(MOMENT, again.next()).await {
        seen.push(m.text()?.to_string());
    }
    assert_eq!(seen, ["1", "2", "3", "4"]);
    drop((two, receipt));
    Ok(())
}

#[tokio::test]
async fn unsubscribing_loses_nothing() -> Result {
    let (broker, url) = broker(|b| b).await;
    let options = || Client::options(&url).client_id("worker").keep_session(Duration::from_secs(60)).receive_maximum(500);
    let worker = options().connect().await?;
    let mut jobs = worker.subscribe("jobs").await?;
    for n in 0..200 {
        broker.publish("jobs", n, false)?;
    }
    jobs.unsubscribe();
    for n in 0..200 {
        assert_eq!(next(&mut jobs).await.text()?, n.to_string());
    }
    assert!(tokio::time::timeout(Duration::from_secs(5), jobs.next()).await.expect("it ends").is_none());
    broker.publish("jobs", "more", false)?;
    let mut again = worker.subscribe("jobs").await?;
    drop(jobs);
    broker.publish("jobs", "again", false)?;
    assert_eq!(next(&mut again).await.text()?, "again");
    Ok(())
}

#[tokio::test]
async fn last_wills() -> Result {
    let (broker, url) = broker(|b| b).await;
    let watcher = Client::connect(&url).await?;
    let mut online = watcher.subscribe("online/#").await?;
    let lamp = |will: LastWill| Client::options(&url).client_id("lamp").last_will(will).connect();
    let client = lamp(LastWill::new("online/lamp", false).retain()).await?;
    client.disconnect().await;
    nothing(&mut online).await;
    let client = lamp(LastWill::new("online/lamp", false).retain()).await?;
    assert!(broker.disconnect("lamp"));
    assert_eq!(next(&mut online).await.text()?, "false");
    assert_eq!(broker.topics("online/#"), ["online/lamp"]);
    client.disconnect().await;
    // It is back before the delay ends.
    let will = || LastWill::new("online/lamp", "late").delay(Duration::from_secs(1));
    let options = || Client::options(&url).client_id("lamp2").keep_session(Duration::from_secs(60)).last_will(will());
    let client = options().backoff(Duration::from_millis(20), Duration::from_millis(50)).connect().await?;
    broker.disconnect("lamp2");
    until("it is back", || client.is_connected() && broker.clients().iter().any(|c| c.client_id == "lamp2")).await;
    tokio::time::sleep(Duration::from_millis(2200)).await;
    nothing(&mut online).await;
    Ok(())
}

#[tokio::test]
async fn accounts_and_their_rights() -> Result {
    let heard: Arc<Mutex<Vec<String>>> = Arc::default();
    let log = heard.clone();
    let (broker, url) = broker(|b| {
        b.account(Account::new("sensor").password("s1").publish("home/{client}/#").messages_per_second(1000))
            .account(Account::new("app").password("s2").subscribe("home/#").deny("home/secret/#").max_clients(1))
            .login(|visitor: Visitor| async move {
                match visitor.token()? {
                    "token-7" => Ok(Account::new("seven").topics("seven/#")),
                    _ => Err(chyabrung_core::Error::unauthorized("no such token")),
                }
            })
            .rule(|_, _, topic| !topic.contains("forbidden"))
            .lock_out(5, Duration::from_secs(60))
            .on_event(move |event| log.lock().unwrap().push(format!("{event:?}")))
    })
    .await;
    let with = |user: &str, password: &str, id: &str| Client::options(&url).login(user, password).client_id(id);
    let sensor = with("sensor", "s1", "kitchen").connect().await?;
    let app = with("app", "s2", "app").connect().await?;
    let mut all = app.subscribe("home/#").await?;
    sensor.publish("home/kitchen/t", 1).await?;
    assert_eq!(next(&mut all).await.text()?, "1");
    // Topics of others.
    for qos in 1..3u8 {
        assert_eq!(sensor.publish("home/garage/t", 1).qos(qos).await.unwrap_err().status(), 403);
    }
    assert_eq!(sensor.publish("home/kitchen/forbidden", 1).await.unwrap_err().status(), 403);
    assert_eq!(sensor.subscribe("home/#").await.unwrap_err().status(), 403);
    assert_eq!(app.subscribe("#").await.unwrap_err().status(), 403);
    assert_eq!(app.subscribe("$share/g/#").await.unwrap_err().status(), 403);
    assert_eq!(app.subscribe("home/secret/#").await.unwrap_err().status(), 403);
    assert!(sensor.is_connected() && app.is_connected());
    // Denied topics stay hidden in a wide subscription.
    broker.publish("home/secret/code", "1234", false)?;
    broker.publish("home/open", "x", false)?;
    assert_eq!(next(&mut all).await.text()?, "x");
    // A client id that could widen a rule.
    let sly = with("sensor", "s1", "+").connect().await?;
    assert!(sly.publish("home/kitchen/t", 1).await.is_err());
    // Tokens, a full account, a stolen client id, a last will.
    with("x", "token-7", "t").connect().await?.publish("seven/x", 1).await?;
    assert!(with("app", "s2", "app2").connect().await.is_err(), "one client per account");
    assert!(with("sensor", "s1", "app").connect().await.is_err(), "the client id of somebody else");
    assert!(app.is_connected());
    let will = with("sensor", "s1", "kitchen2").last_will(LastWill::new("home/garage/x", 1));
    assert_eq!(will.connect().await.unwrap_err().status(), 403);
    // Guessing.
    for (user, password) in [("app", "s1"), ("nobody", "x"), ("app", ""), ("app", "S2"), ("app", "s")] {
        assert_eq!(with(user, password, "g").connect().await.unwrap_err().status(), 401, "{user} {password}");
    }
    assert!(with("sensor", "s1", "g").connect().await.is_err(), "locked out");
    assert!(app.is_connected(), "others stay");
    let heard = heard.lock().unwrap().join("\n");
    for part in ["LockedOut", "Denied", "Refused", "Connected", "Subscribed"] {
        assert!(heard.contains(part), "{part}");
    }
    assert!(!heard.contains("token-7") && !heard.contains("s1"), "no secrets in events");
    Ok(())
}

#[tokio::test]
async fn nobody_outside_gets_in_without_a_login() {
    let why = Broker::new().listen("0.0.0.0:0").start().await.unwrap_err();
    assert!(why.message().contains("anybody could log in"), "{}", why.message());
    assert!(Broker::new().listen("0.0.0.0:0").anonymous(Account::new("guest").topics("public/#")).start().await.is_ok());
}

#[tokio::test]
async fn addresses_can_be_kept_out() -> Result {
    let (_b, url) = broker(|b| b.block_ips(["127.0.0.0/8"])).await;
    assert!(Client::connect(&url).await.is_err());
    let (_b, url) = broker(|b| b.allow_ips(["10.0.0.0/8"])).await;
    assert!(Client::connect(&url).await.is_err());
    let (_b, url) = broker(|b| b.allow_ips(["127.0.0.1"]).connections_per_minute(2)).await;
    assert!(Client::connect(&url).await.is_ok() && Client::connect(&url).await.is_ok() && Client::connect(&url).await.is_err());
    assert!(Broker::new().allow_ips(["300.1.1.1"]).start().await.is_err());
    Ok(())
}

#[tokio::test]
async fn scram_logins() -> Result {
    let (broker, url) = broker(|b| b.method(Scram::users([("ann", "secret")]), |user, _| Ok(Account::new(user).full_access()))).await;
    let client = Client::options(&url).method(Scram::login("ann", "secret")).connect().await?;
    client.publish("x", 1).await?;
    assert_eq!(broker.clients()[0].user, "ann");
    client.login_again().await?;
    client.publish("x", 2).await?;
    assert!(client.is_connected());
    assert_eq!(Client::options(&url).method(Scram::login("ann", "other")).connect().await.unwrap_err().status(), 401);
    assert_eq!(Client::connect(&url).await.unwrap_err().status(), 401, "no login at all");
    Ok(())
}

#[tokio::test]
async fn what_is_turned_off_is_refused() -> Result {
    let (_b, url) = broker(|b| b.max_qos(1).without_retain().without_wildcards().without_shared_subscriptions().max_packet_size(2000)).await;
    let client = Client::connect(&url).await?;
    let server = client.ready().await?;
    assert_eq!((server.maximum_qos, server.retain, server.wildcards, server.shared_subscriptions), (QoS::AtLeastOnce, false, false, false));
    assert!(client.publish("a", 1).qos(2).await.is_err());
    assert!(client.publish("a", 1).retain().await.is_err());
    assert!(client.subscribe("a/+").await.is_err());
    assert!(client.subscribe("$share/g/a").await.is_err());
    assert_eq!(client.publish("a", vec![0; 3000]).await.unwrap_err().status(), 413);
    client.publish("a", vec![0; 1000]).await?;
    assert!(client.is_connected());
    Ok(())
}

#[tokio::test]
async fn messages_can_be_changed_on_the_way() -> Result {
    let (broker, url) = broker(|b| {
        b.filter(|client, mut message| {
            if message.topic == "drop" {
                return None;
            }
            message.data = format!("{}:{}", client.client_id, message.text().ok()?).into();
            Some(message)
        })
    })
    .await;
    let client = Client::options(&url).client_id("c").connect().await?;
    let mut all = client.subscribe("#").await?;
    client.publish("drop", 1).await?;
    client.publish("x", 1).await?;
    assert_eq!(next(&mut all).await.text()?, "c:1");
    assert!(!broker.disconnect("nobody"));
    Ok(())
}

#[tokio::test]
async fn a_slow_reader_does_not_hold_up_others() -> Result {
    let (broker, url) = broker(|b| b.max_queued(50, 1 << 20)).await;
    let slow = Client::options(&url).receive_maximum(1).connect().await?;
    let mut stuck = slow.subscribe("x").await?;
    let fast = Client::connect(&url).await?;
    let mut quick = fast.subscribe("x").await?;
    let sender = Client::connect(&url).await?;
    sender.publish("x", 0).await?;
    let _held = next(&mut stuck).await;
    assert_eq!(next(&mut quick).await.text()?, "0");
    for n in 1..200 {
        sender.publish("x", n).await?;
        assert_eq!(next(&mut quick).await.text()?, n.to_string());
    }
    assert!(broker.stats().dropped >= 140, "{:?}", broker.stats());
    Ok(())
}

#[tokio::test]
async fn bridges() -> Result {
    let (cloud, url) = broker(|b| b).await;
    let options = Client::options(&url).client_id("house").backoff(Duration::from_millis(50), Duration::from_millis(100));
    let house = Broker::new().bridge(Bridge::new(options).send("home/#").receive("home/#").prefix("houses/7/")).start().await?;
    let (there, here) = (cloud.client().await?, house.client().await?);
    let (mut up, mut down) = (there.subscribe("#").await?, here.subscribe("#").await?);
    until("the bridge listens", || cloud.stats().subscriptions >= 2 && house.stats().subscriptions >= 2).await;
    here.publish("home/t", 21).property("unit", "C").await?;
    let message = next(&mut up).await;
    assert_eq!((message.topic.as_str(), message.text()?, message.property("unit")), ("houses/7/home/t", "21", Some("C")));
    assert_eq!(next(&mut down).await.topic, "home/t");
    there.publish("houses/7/home/lamp", "on").await?;
    assert_eq!(next(&mut up).await.topic, "houses/7/home/lamp");
    assert_eq!(next(&mut down).await.topic, "home/lamp");
    // Nothing goes in circles.
    nothing(&mut up).await;
    nothing(&mut down).await;
    Ok(())
}

#[tokio::test]
async fn clients_follow_a_server_that_moved() -> Result {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (broker, _) = broker(|b| b).await;
    let to = broker.addresses()[0].to_string();
    let old = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("mqtt://{}", old.local_addr()?);
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = old.accept().await.unwrap();
            let _ = stream.read(&mut [0; 500]).await;
            let mut answer = vec![0x20, to.len() as u8 + 6, 0, 0x9D, to.len() as u8 + 3, 0x1C, 0, to.len() as u8];
            answer.extend(to.as_bytes());
            stream.write_all(&answer).await.unwrap();
        }
    });
    let client = Client::connect(&url).await?;
    client.publish("x", 1).await?;
    assert_eq!(broker.stats().clients, 1);
    Ok(())
}

#[tokio::test]
async fn errors_explain_themselves() {
    let why = Client::connect("mqtt://127.0.0.1:9").await.unwrap_err();
    assert!(why.message().contains("can't connect to the MQTT server 127.0.0.1:9"), "{}", why.message());
    assert!(Client::connect("localhost").await.unwrap_err().message().contains("mqtt://127.0.0.1:1883"));
    let (_b, url) = broker(|b| b).await;
    let client = Client::connect(&url).await.unwrap();
    assert!(client.publish("a/+", 1).await.is_err() && client.subscribe("a/#/b").await.is_err());
    assert!(client.ask("nobody", 1).await.unwrap_err().message().contains("nobody answers"));
    let offline = Client::options("mqtt://127.0.0.1:9").offline_buffer(2).timeout(Duration::from_millis(500)).start().unwrap();
    offline.publish("a", 1).later().unwrap();
    offline.publish("a", 1).later().unwrap();
    assert!(offline.publish("a", 1).later().unwrap_err().message().contains("full"));
    assert!(offline.publish("a", 1).await.is_err());
}
