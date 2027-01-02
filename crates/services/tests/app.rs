//! Messages inside one app, and what is refused.

use chyabrung_core::prelude::*;
use chyabrung_services::{self as service, Inbox, Message, Messages, Reply, Service, ServiceApp, Transport};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn serve(app: App) -> tokio::task::JoinHandle<Result<()>> {
    tokio::spawn(app.try_listen("127.0.0.1:0"))
}

async fn problem(service: Service) -> String {
    let started = tokio::time::timeout(Duration::from_secs(5), App::bare().service(service).try_listen("127.0.0.1:0")).await;
    started.expect("the app should not start").unwrap_err().message().to_string()
}

async fn nothing() {}

#[tokio::test]
async fn mistakes_stop_the_app_with_a_reason() {
    let twice = Service::new("a", |m| {
        m.answer("x.y", nothing);
        m.answer("x.y", nothing);
    });
    assert!(problem(twice).await.contains("two handlers"));
    let overlap = Service::new("a", |m| {
        m.on("x.*", nothing);
        m.on("x.y", nothing);
    });
    assert!(problem(overlap).await.contains("arrive twice"));
    let both = Service::new("a", |m| {
        m.on("x.y", nothing);
        m.answer("x.y", nothing);
    });
    assert!(problem(both).await.contains("names of their own"));
    let star = Service::new("a", |m| {
        m.answer("x.*", nothing);
    });
    assert!(problem(star).await.contains("messages.on"));
    assert!(problem(Service::new("my service", |_| {})).await.contains("letters"));
    assert!(problem(Service::new("a", |_| {}).url("ftp://x")).await.contains("ftp://"));
    #[cfg(feature = "redis")]
    {
        let star = Service::new("a", |m| {
            m.on("x.*", nothing);
        });
        assert!(problem(star.url("redis://127.0.0.1:1")).await.contains("no `*`"));
    }
}

#[tokio::test]
async fn names_and_connections_are_checked_when_sending() {
    let app = App::bare().service(Service::client("one")).into_service().unwrap();
    app.scope(async {
        assert!(service::emit("a b", ()).await.unwrap_err().message().contains("letters"));
        assert!(service::emit("a.*", ()).await.unwrap_err().message().contains('*'));
        let error = service::emit("a.b", ()).via("two").await.unwrap_err();
        assert!(error.message().contains("Service::client(\"two\")"), "{error}");
        service::emit("a.b", ()).via("one").await.unwrap();
    })
    .await;
}

/// The way of your own from the docs: a list of notes on a board.
#[tokio::test]
async fn a_transport_of_your_own() {
    #[derive(Clone, Default)]
    struct Board(Arc<Mutex<Vec<Message>>>);

    #[async_trait::async_trait]
    impl Transport for Board {
        async fn emit(&self, message: Message) -> Result<()> {
            self.0.lock().unwrap().push(message);
            Ok(())
        }
        async fn ask(&self, message: Message) -> Result<Reply> {
            Err(Error::unavailable(format!("nobody reads `{}`", message.name)))
        }
        async fn listen(&self, inbox: Inbox) -> Result<()> {
            while !inbox.is_stopped() {
                let notes: Vec<Message> = std::mem::take(&mut *self.0.lock().unwrap());
                for note in notes {
                    let to = inbox.clone();
                    inbox.spawn(async move {
                        to.event(note).await;
                    });
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            Ok(())
        }
    }

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Value>();
    let board = Board::default();
    serve(App::bare().service(
        Service::new("reader", move |messages: &mut Messages| {
            messages.on("notes.added", move |Json(note): Json<Value>| {
                let tx = tx.clone();
                async move { tx.send(note).unwrap() }
            });
        })
        .transport(board.clone()),
    ));
    let writer = App::bare().service(Service::client("board").transport(board)).into_service().unwrap();
    writer.scope(async { service::emit("notes.added", json!({ "text": "hi" })).await.unwrap() }).await;
    let note = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await.unwrap().unwrap();
    assert_eq!(note, json!({ "text": "hi" }));
}
