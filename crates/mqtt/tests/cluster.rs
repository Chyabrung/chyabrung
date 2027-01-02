//! Several brokers that work as one.

use chyabrung_mqtt::*;
use std::time::Duration;

type Result<T = ()> = chyabrung_core::Result<T>;

const SECRET: &str = "0123456789abcdef0123456789abcdef";

fn port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

async fn until(what: &str, done: impl Fn() -> bool) {
    for _ in 0..1500 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("waited 15 seconds for: {what}");
}

async fn next(messages: &mut Messages) -> Message {
    tokio::time::timeout(Duration::from_secs(5), messages.next()).await.expect("a message in 5 seconds").unwrap()
}

fn node(at: usize, ports: &[u16]) -> Cluster {
    let mut cluster = Cluster::new(format!("node-{at}"), format!("127.0.0.1:{}", ports[at]), SECRET);
    for port in ports {
        cluster = cluster.peer(format!("127.0.0.1:{port}"));
    }
    cluster
}

async fn three() -> Result<Vec<RunningBroker>> {
    let ports: Vec<u16> = (0..3).map(|_| port()).collect();
    let mut all = Vec::new();
    for at in 0..3 {
        all.push(Broker::new().listen("127.0.0.1:0").cluster(node(at, &ports)).start().await?);
    }
    until("the brokers found each other", || all.iter().all(|b| b.stats().cluster.len() == 2)).await;
    Ok(all)
}

fn url(broker: &RunningBroker) -> String {
    format!("mqtt://{}", broker.addresses()[0])
}

/// A message sent at one broker until it arrives: routes need a moment to get around.
async fn arrives(from: &Client, topic: &str, to: &mut Messages) {
    for _ in 0..100 {
        from.publish(topic, "probe").await.unwrap();
        if tokio::time::timeout(Duration::from_millis(50), to.next()).await.is_ok() {
            while tokio::time::timeout(Duration::from_millis(100), to.next()).await.is_ok() {}
            return;
        }
    }
    panic!("no route for {topic}");
}

#[tokio::test(flavor = "multi_thread")]
async fn messages_reach_clients_of_other_brokers() -> Result {
    let brokers = three().await?;
    let (a, b, c) = (Client::connect(&url(&brokers[0])).await?, Client::connect(&url(&brokers[1])).await?, Client::connect(&url(&brokers[2])).await?);
    let mut far = b.subscribe("home/#").await?;
    let mut own = a.subscribe("home/+").await?;
    arrives(&a, "home/x", &mut far).await;
    while tokio::time::timeout(Duration::from_millis(100), own.next()).await.is_ok() {}
    for n in 0..200 {
        a.publish("home/y", n).qos(2).later()?;
    }
    for n in 0..200 {
        assert_eq!(next(&mut far).await.text()?, n.to_string());
        assert_eq!(next(&mut own).await.text()?, n.to_string());
    }
    // Retained messages are everywhere, and go away everywhere.
    a.publish("state", "on").retain().await?;
    until("the state is at the others", || brokers[2].retained("state").is_some()).await;
    assert_eq!(next(&mut c.subscribe("state").await?).await.text()?, "on");
    c.publish("state", "").retain().await?;
    until("it is gone", || brokers.iter().all(|b| b.retained("state").is_none())).await;
    // A group over all brokers gets each message once.
    let mut first = b.subscribe("jobs").group("workers").await?;
    let mut second = c.subscribe("jobs").group("workers").await?;
    tokio::time::sleep(Duration::from_millis(500)).await;
    for n in 0..60 {
        a.publish("jobs", n).await?;
    }
    let mut seen = Vec::new();
    loop {
        tokio::select! {
            Some(m) = first.next() => seen.push(m.text()?.parse::<u32>().unwrap()),
            Some(m) = second.next() => seen.push(m.text()?.parse().unwrap()),
            () = tokio::time::sleep(Duration::from_millis(500)) => break,
        }
    }
    seen.sort();
    assert_eq!(seen, (0..60).collect::<Vec<_>>());
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_moves_and_a_broker_fails() -> Result {
    let brokers = three().await?;
    let lamp = |b: &RunningBroker| Client::options(&url(b)).client_id("lamp").keep_session(Duration::from_secs(600)).connect();
    let first = lamp(&brokers[0]).await?;
    let messages = first.subscribe("lamp").await?;
    std::mem::forget(messages);
    first.disconnect().await;
    let sender = Client::connect(&url(&brokers[2])).await?;
    tokio::time::sleep(Duration::from_millis(500)).await;
    for n in 0..5 {
        sender.publish("lamp", n).await?;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    let second = lamp(&brokers[1]).await?;
    assert!(second.ready().await?.session_present, "the session moved");
    let mut messages = second.subscribe("lamp").await?;
    for n in 0..5 {
        assert_eq!(next(&mut messages).await.text()?, n.to_string());
    }
    // One broker stops: its client goes to another one from its list.
    let both = format!("mqtt://{},{}", brokers[0].addresses()[0], brokers[2].addresses()[0]);
    let moving = Client::options(&both).backoff(Duration::from_millis(50), Duration::from_millis(200)).connect().await?;
    let mut news = moving.subscribe("news").await?;
    brokers[0].stop().await;
    until("the client moved", || moving.is_connected() && brokers[2].stats().clients == 2).await;
    arrives(&second, "news", &mut news).await;
    until("the others noticed", || brokers[1].stats().cluster.len() == 1).await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn new_clients_go_where_the_fewest_are() -> Result {
    let (inside, outside) = ([port(), port()], [port(), port()]);
    let mut all = Vec::new();
    for (at, port) in outside.into_iter().enumerate() {
        let address = format!("127.0.0.1:{port}");
        all.push(Broker::new().listen(&address).cluster(node(at, &inside).balance(&address)).start().await?);
    }
    until("they found each other", || all.iter().all(|b| b.stats().cluster.len() == 1)).await;
    let mut clients = Vec::new();
    for _ in 0..20 {
        clients.push(Client::connect(&url(&all[0])).await?);
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    let (a, b) = (all[0].stats().clients, all[1].stats().clients);
    assert!(a + b == 20 && b > 0, "{a} and {b}");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn only_brokers_with_the_secret() -> Result {
    let ports = [port(), port()];
    let good = Broker::new().cluster(node(0, &ports)).start().await?;
    let other = "f".repeat(32);
    let bad = Cluster::new("node-1", format!("127.0.0.1:{}", ports[1]), other).peer(format!("127.0.0.1:{}", ports[0]));
    let bad = Broker::new().cluster(bad).start().await?;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(good.stats().cluster.is_empty() && bad.stats().cluster.is_empty());
    let short = Broker::new().cluster(Cluster::new("a", "127.0.0.1:0", "short")).start().await;
    assert!(short.is_err());
    Ok(())
}
