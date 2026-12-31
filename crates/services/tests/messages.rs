//! The same story over every way to travel. Tests for a message server run
//! when its address is set, for example `CHY_TEST_NATS_URL=nats://127.0.0.1:4222`.

use chyabrung_core::prelude::*;
use chyabrung_services::{self as service, Failed, Message, Messages, Service, ServiceApp};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

type Log = Arc<Mutex<Vec<String>>>;

#[derive(Clone)]
struct Seen {
    copy: &'static str,
    log: Log,
    tries: Arc<AtomicU32>,
}

impl Seen {
    fn add(&self, text: impl std::fmt::Display) {
        self.log.lock().unwrap().push(format!("{}: {text}", self.copy));
    }
}

fn log(log: &Log) -> Vec<String> {
    let mut all = log.lock().unwrap().clone();
    all.sort();
    all
}

#[derive(Deserialize)]
struct Find {
    id: i64,
}

async fn find(message: Message, Json(find): Json<Find>) -> Result<Json<Value>> {
    if find.id == 0 {
        return Err(Error::not_found("No such order").with_details(json!({ "id": 0 })));
    }
    assert!(!message.id().is_empty());
    Ok(Json(json!({ "id": find.id, "name": "Café ☕", "price": 12.5, "big": 9007199254740993i64 })))
}

async fn paid(State(seen): State<Seen>, message: Message, Json(data): Json<Value>) {
    seen.add(format!("{} {}", message.name.replace('/', "."), data["order"]));
}

async fn shaky(State(seen): State<Seen>) -> Result<()> {
    if seen.tries.fetch_add(1, Ordering::SeqCst) == 0 {
        return Err(Error::internal("not yet"));
    }
    seen.add("worked at last");
    Ok(())
}

async fn staff_only(req: Request, next: Next) -> Result<Response> {
    if req.headers().get("authorization").is_none() {
        return Err(Error::unauthorized("Who are you?"));
    }
    Ok(next(req).await)
}

struct Names {
    find: String,
    secret: String,
    text: String,
    paid: String,
    shaky: String,
    refused: String,
}

/// Names that no earlier run used.
fn names() -> Names {
    let run = format!("t{}", &uuid::Uuid::new_v4().simple().to_string()[..10]);
    let name = |n: &str| format!("{run}.{n}");
    Names { find: name("find"), secret: name("secret"), text: name("text"), paid: name("paid"), shaky: name("shaky"), refused: name("refused") }
}

fn start(url: Option<&str>, name: &str, copy: &'static str, seen: &Log, messages: impl FnOnce(&mut Messages)) -> tokio::task::JoinHandle<()> {
    let mut service = Service::new(name, messages).retry_after(100.milliseconds()).on_failed(|State(seen): State<Seen>, failed: Failed| async move {
        seen.add(format!("gave up after {} tries ({})", failed.tries, failed.status));
    });
    if let Some(url) = url {
        service = service.url(url);
    }
    let app = App::bare().state(Seen { copy, log: seen.clone(), tries: Arc::default() }).service(service);
    tokio::spawn(async move { app.try_listen("127.0.0.1:0").await.unwrap() })
}

/// An app that sends to `url`.
async fn with<T>(url: &str, work: impl std::future::Future<Output = T>) -> T {
    let app = App::bare().service(Service::client("others").url(url)).into_service().unwrap();
    app.scope(work).await
}

async fn until(what: &str, done: impl Fn() -> bool) {
    for _ in 0..200 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("waited 20 seconds for: {what}");
}

async fn story(url: &str) {
    let _ = tracing_subscriber::fmt().with_env_filter("chyabrung=debug,warn").with_test_writer().try_init();
    let n = Arc::new(names());
    let run = n.find.split('.').next().unwrap().to_string();
    let seen = Log::default();
    let orders = |copy| {
        let n = n.clone();
        start(Some(url), &format!("{run}-orders"), copy, &seen, move |messages| {
            messages.answer(&n.find, find);
            messages.answer(&n.text, || async { "plain \"text\"" });
            messages.middleware(staff_only).group(|messages| {
                messages.answer(&n.secret, || async { Json(json!({ "ok": true })) });
            });
            messages.on(&n.paid, paid);
        })
    };
    let first = orders("a");
    let _second = orders("b");
    let stock_names = n.clone();
    let _stock = start(Some(url), &format!("{run}-stock"), "stock", &seen, move |messages| {
        messages.on(&stock_names.paid, paid);
        messages.on(&stock_names.shaky, shaky);
        messages.on(&stock_names.refused, |Json(_): Json<Find>| async {}).tries(5);
    });

    with(url, async {
        // Wait until the services listen.
        let mut found: Result<Value> = Err(Error::internal("not asked"));
        for _ in 0..60 {
            found = service::ask(&n.find, json!({ "id": 7 })).timeout(1.seconds()).await;
            if found.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(found.unwrap(), json!({ "id": 7, "name": "Café ☕", "price": 12.5, "big": 9007199254740993i64 }));
        tokio::time::sleep(Duration::from_secs(3)).await;

        let error = service::ask::<Value>(&n.find, json!({ "id": 0 })).await.unwrap_err();
        assert_eq!((error.status().as_u16(), error.message()), (404, "No such order"));
        assert_eq!(error.details().unwrap()["id"], 0);

        let text: String = service::ask(&n.text, ()).await.unwrap();
        assert_eq!(text, "plain \"text\"");

        assert_eq!(service::ask::<Value>(&n.secret, ()).await.unwrap_err().status().as_u16(), 401);
        let secret: Value = service::ask(&n.secret, ()).header("Authorization", "Bearer x").await.unwrap();
        assert_eq!(secret["ok"], true);

        let nobody = service::ask::<Value>(format!("{}x", n.find), ()).timeout(2.seconds()).await.unwrap_err();
        assert!(matches!(nobody.status().as_u16(), 503 | 504), "{nobody:?}");

        // Many questions at once get their own answers.
        let many = futures_util::future::join_all((1..=60).map(|id| {
            let ask = service::ask::<Value>(&n.find, json!({ "id": id }));
            async move { (id, ask.await.unwrap()["id"].as_i64()) }
        }));
        for (id, answer) in many.await {
            assert_eq!(answer, Some(id));
        }

        // Each service gets each event once, whichever copy handles it.
        for order in 1..=20 {
            service::emit(&n.paid, json!({ "order": order })).key(order.to_string()).await.unwrap();
        }
        service::emit(&n.shaky, ()).await.unwrap();
        service::emit(&n.refused, json!({ "id": "not a number" })).await.unwrap();
        until("20 events for each of 2 services, a retry and a refusal", || log(&seen).len() >= 42).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        let all = log(&seen);
        assert_eq!(all.len(), 42, "{all:#?}");
        for order in 1..=20 {
            let end = format!(" {order}");
            let of: Vec<_> = all.iter().filter(|l| l.contains(&n.paid) && l.ends_with(&end)).collect();
            assert_eq!(of.len(), 2, "{of:?}");
            assert_eq!(of.iter().filter(|l| l.starts_with("stock")).count(), 1, "{of:?}");
        }
        assert!(all.contains(&"stock: worked at last".to_string()), "{all:?}");
        let refused = all.iter().find(|l| l.contains("gave up")).unwrap();
        assert!(refused.starts_with("stock: gave up after 1 tries (4"), "{refused}");
    })
    .await;
    first.abort();
}

/// Events that are sent while a service does not run arrive when it is back.
async fn kept(url: &str) {
    let name = names().paid;
    let service_name = format!("{}-kept", name.split('.').next().unwrap());
    let seen = Log::default();
    let run = |copy: &'static str| {
        let (url, name, service_name, seen) = (url.to_string(), name.clone(), service_name.clone(), seen.clone());
        // A runtime of its own, so that dropping it stops everything at once.
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        runtime.spawn(async move {
            start(Some(&url), &service_name, copy, &seen, move |messages| {
                messages.on(&name, paid);
            })
            .await
        });
        runtime
    };
    let first = run("first");
    tokio::time::sleep(Duration::from_secs(8)).await;
    first.shutdown_background();
    tokio::time::sleep(Duration::from_secs(1)).await;
    with(url, async { service::emit(&name, json!({ "order": 5 })).await.unwrap() }).await;
    let second = run("second");
    for _ in 0..700 {
        if !log(&seen).is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    second.shutdown_background();
    assert_eq!(log(&seen), [format!("second: {name} 5")]);
}

/// `*` in names, for servers that know it.
async fn wildcards(url: &str) {
    let run = names().paid.replace(".paid", "");
    let seen = Log::default();
    let (one, all) = (format!("{run}.rooms.*.temperature"), format!("{run}.doors.**"));
    let _service = start(Some(url), &run, "w", &seen, move |messages| {
        messages.on(&one, paid);
        messages.on(&all, paid);
    });
    tokio::time::sleep(Duration::from_secs(3)).await;
    with(url, async {
        for name in ["rooms.kitchen.temperature", "rooms.kitchen.light", "doors.front.left.open"] {
            service::emit(format!("{run}.{name}"), json!({ "order": 1 })).await.unwrap();
        }
    })
    .await;
    until("two events", || log(&seen).len() >= 2).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(log(&seen), [format!("w: {run}.doors.front.left.open 1"), format!("w: {run}.rooms.kitchen.temperature 1")]);
}

/// A door to `url` that can be shut: both sides then lose their connection.
struct Door {
    url: String,
    shut: tokio::sync::watch::Sender<u32>,
}

impl Door {
    async fn to(url: &str) -> Self {
        Self::slow(url, Duration::ZERO).await
    }

    /// Opens only after a while.
    async fn slow(url: &str, wait: Duration) -> Self {
        let (scheme, rest) = url.split_once("://").unwrap();
        let (login, host) = rest.rsplit_once('@').map_or(("", rest), |(l, h)| (l, h));
        let host = host.to_string();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = listener.local_addr().unwrap();
        let url = if login.is_empty() { format!("{scheme}://{at}") } else { format!("{scheme}://{login}@{at}") };
        let shut = tokio::sync::watch::Sender::new(0);
        let signal = shut.clone();
        tokio::spawn(async move {
            while let Ok((mut from, _)) = listener.accept().await {
                let host = host.clone();
                let mut signal = signal.subscribe();
                signal.mark_unchanged();
                tokio::spawn(async move {
                    tokio::time::sleep(wait).await;
                    let mut to = tokio::net::TcpStream::connect(&host).await.unwrap();
                    tokio::select! {
                        _ = tokio::io::copy_bidirectional(&mut from, &mut to) => {}
                        _ = signal.changed() => {}
                    }
                });
            }
        });
        Self { url, shut }
    }
}

/// After a lost connection, asking and listening work again by themselves.
async fn comes_back(url: &str) {
    let door = Door::to(url).await;
    let n = names();
    let run = n.find.split('.').next().unwrap().to_string();
    let seen = Log::default();
    let (find_name, paid_name) = (n.find.clone(), n.paid.clone());
    let _service = start(Some(&door.url), &run, "s", &seen, move |messages| {
        messages.answer(&find_name, find);
        messages.on(&paid_name, paid);
    });
    with(&door.url, async {
        for round in 1..=3 {
            let mut last = None;
            let works = async {
                loop {
                    let answer = service::ask::<Value>(&n.find, json!({ "id": 7 })).timeout(1.seconds()).await;
                    match answer {
                        Ok(_) => break,
                        Err(e) => last = Some(e),
                    }
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            };
            if tokio::time::timeout(Duration::from_secs(20), works).await.is_err() {
                panic!("round {round}: no answer any more: {last:?}");
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
            service::emit(&n.paid, json!({ "order": round })).await.unwrap();
            until("the event of this round", || log(&seen).iter().any(|l| l.ends_with(&format!(" {round}")))).await;
            door.shut.send_modify(|n| *n += 1);
        }
    })
    .await;
}

/// Connecting goes on when a question gives up, so the next one is answered.
async fn slow_connection(url: &str) {
    let n = names();
    let run = n.find.split('.').next().unwrap().to_string();
    let find_name = n.find.clone();
    let _service = start(Some(url), &run, "s", &Log::default(), move |messages| {
        messages.answer(&find_name, find);
    });
    let door = Door::slow(url, Duration::from_millis(900)).await;
    with(&door.url, async {
        for _ in 0..40 {
            if service::ask::<Value>(&n.find, json!({ "id": 7 })).timeout(300.milliseconds()).await.is_ok() {
                return;
            }
        }
        panic!("the connection never got ready");
    })
    .await;
}

fn server(key: &str) -> Option<String> {
    let url = std::env::var(key).ok();
    if url.is_none() {
        eprintln!("skipped: {key} is not set");
    }
    url
}

macro_rules! on_server {
    ($($feature:literal $key:literal: $($test:ident $run:ident)*;)*) => {$($(
        #[cfg(feature = $feature)]
        #[tokio::test(flavor = "multi_thread")]
        async fn $test() {
            if let Some(url) = server($key) {
                $run(&url).await;
            }
        }
    )*)*};
}

on_server! {
    "redis" "CHY_TEST_REDIS_URL": redis_story story redis_slow_connection slow_connection redis_keeps_events kept redis_comes_back comes_back;
    "nats" "CHY_TEST_NATS_URL": nats_story story nats_slow_connection slow_connection nats_wildcards wildcards nats_comes_back comes_back;
    "mqtt" "CHY_TEST_MQTT_URL": mqtt_story story mqtt_slow_connection slow_connection mqtt_wildcards wildcards mqtt_comes_back comes_back;
    "rabbitmq" "CHY_TEST_RABBITMQ_URL": rabbitmq_story story rabbitmq_slow_connection slow_connection rabbitmq_keeps_events kept rabbitmq_wildcards wildcards rabbitmq_comes_back comes_back;
    "kafka" "CHY_TEST_KAFKA_URL": kafka_story story kafka_slow_connection slow_connection kafka_keeps_events kept;
}

/// A server that is not there gives an error instead of waiting forever.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_is_down_is_an_error() {
    let urls: Vec<&str> = vec![
        #[cfg(feature = "redis")]
        "redis://127.0.0.1:9",
        #[cfg(feature = "nats")]
        "nats://127.0.0.1:9",
        #[cfg(feature = "mqtt")]
        "mqtt://127.0.0.1:9",
        #[cfg(feature = "rabbitmq")]
        "amqp://ann:secret@127.0.0.1:9",
        #[cfg(feature = "kafka")]
        "kafka://127.0.0.1:9",
    ];
    futures_util::future::join_all(urls.into_iter().map(|url| async move {
        let error = with(url, async { service::emit("orders.paid", ()).await }).await.unwrap_err();
        assert_eq!(error.status().as_u16(), 503, "{url}: {error:?}");
        assert!(!format!("{error:?}").contains("secret"), "{error:?}");
        let error = with(url, async { service::ask::<Value>("orders.total", ()).await }).await.unwrap_err();
        assert!(matches!(error.status().as_u16(), 503 | 504), "{url}: {error:?}");
    }))
    .await;
}
