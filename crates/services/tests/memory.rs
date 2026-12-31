//! Messages without a server. One test: code outside of a request uses the
//! app that runs in this process.

use chyabrung_core::prelude::*;
use chyabrung_services::{self as service, Service, ServiceApp};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn serve(app: App) -> tokio::task::JoinHandle<Result<()>> {
    tokio::spawn(app.try_listen("127.0.0.1:0"))
}

#[tokio::test]
async fn without_a_server_messages_stay_in_the_app() {
    #[derive(Clone, Default)]
    struct Seen(Arc<Mutex<Vec<i64>>>);
    async fn double(Json(n): Json<i64>) -> Result<Json<i64>> {
        // Handlers can send messages too, without a request around them.
        service::emit("numbers.doubled", n).await?;
        Ok(Json(n * 2))
    }
    async fn doubled(State(seen): State<Seen>, Json(n): Json<i64>) {
        seen.0.lock().unwrap().push(n);
    }
    let seen = Seen::default();
    serve(App::bare().state(seen.clone()).service(Service::new("numbers", |messages| {
        messages.prefix("numbers").group(|messages| {
            messages.answer("double", double);
            messages.on("doubled", doubled);
            messages.on("doubled", doubled);
        });
    })));
    tokio::time::sleep(Duration::from_millis(200)).await;
    let answer: i64 = service::ask("numbers.double", 21).await.unwrap();
    assert_eq!(answer, 42);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(*seen.0.lock().unwrap(), [21, 21], "both handlers of the event run");

    let nobody = service::ask::<i64>("numbers.half", 21).await.unwrap_err();
    assert_eq!(nobody.status().as_u16(), 503);
    assert!(nobody.message().contains("MESSAGES_URL"), "{nobody}");
}
