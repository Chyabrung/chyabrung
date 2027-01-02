//! Many clients at once: `cargo test --release -p chyabrung-mqtt --test load -- --ignored --nocapture`.

use chyabrung_mqtt::*;
use futures_util::StreamExt;
use std::time::{Duration, Instant};

#[tokio::test(flavor = "multi_thread")]
#[ignore = "takes long, and many ports"]
async fn thousands_of_clients() -> chyabrung_core::Result<()> {
    let count: usize = std::env::var("CLIENTS").ok().and_then(|n| n.parse().ok()).unwrap_or(5000);
    let broker = Broker::new().listen("127.0.0.1:0").max_clients(count + 10).start().await?;
    let url = format!("mqtt://{}", broker.addresses()[0]);
    let started = Instant::now();
    let connect = |n: usize| {
        let url = url.clone();
        async move {
            let client = Client::options(&url).timeout(Duration::from_secs(30)).connect().await?;
            let own = client.subscribe(format!("own/{n}")).await?;
            let all = client.subscribe("all").await?;
            Ok::<_, chyabrung_core::Error>((client, own, all))
        }
    };
    let mut clients = Vec::new();
    let mut connecting = futures_util::stream::iter((0..count).map(connect)).buffer_unordered(200);
    while let Some(client) = connecting.next().await {
        clients.push(client?);
    }
    println!("{count} clients connected in {:?}", started.elapsed());
    assert_eq!(broker.stats().clients, count);
    let sender = Client::connect(&url).await?;
    let started = Instant::now();
    for n in 0..5 {
        sender.publish("all", n).await?;
    }
    for (_, _, all) in &mut clients {
        for n in 0..5 {
            let got = tokio::time::timeout(Duration::from_secs(30), all.next()).await.expect("in time").unwrap();
            assert_eq!(got.text()?, n.to_string());
        }
    }
    println!("{} confirmed messages to everybody in {:?}", count * 5, started.elapsed());
    let started = Instant::now();
    let sends = (0..50_000).map(|n| std::future::IntoFuture::into_future(sender.publish(format!("own/{}", n % count), n)));
    let mut sends = futures_util::stream::iter(sends).buffer_unordered(100);
    while let Some(sent) = sends.next().await {
        sent?;
    }
    println!("50000 messages with QoS 1 from one client in {:?}", started.elapsed());
    assert_eq!(broker.stats().dropped, 0);
    Ok(())
}
