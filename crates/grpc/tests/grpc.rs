//! Questions over gRPC between two apps.

use chyabrung_core::prelude::*;
use chyabrung_grpc::Grpc;
use chyabrung_services::{self as service, Service, ServiceApp};
use serde_json::{json, Value};
use std::time::Duration;

fn serve(app: App) -> tokio::task::JoinHandle<Result<()>> {
    tokio::spawn(app.try_listen("127.0.0.1:0"))
}

async fn problem(service: Service) -> String {
    let started = tokio::time::timeout(Duration::from_secs(5), App::bare().service(service).try_listen("127.0.0.1:0")).await;
    started.expect("the app should not start").unwrap_err().message().to_string()
}

async fn nothing() {}

const PROTO: &str = r#"
    syntax = "proto3";
    package shop;
    import "google/protobuf/empty.proto";
    service Orders {
        rpc Find (FindOrder) returns (Order);
        rpc Forget (FindOrder) returns (google.protobuf.Empty);
        rpc Watch (FindOrder) returns (stream Order);
    }
    message FindOrder { int64 id = 1; }
    enum Status { NEW = 0; PAID = 1; }
    message Order {
        int64 id = 1;
        string customer_name = 2;
        repeated string books = 3;
        Status status = 4;
        optional string note = 5;
    }
"#;

fn proto() -> (tempfile::TempDir, std::path::PathBuf) {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("orders.proto");
    std::fs::write(&file, PROTO).unwrap();
    (folder, file)
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

async fn find(headers: http::HeaderMap, Json(input): Json<Value>) -> Result<Json<Value>> {
    if input["id"] == 0 {
        return Err(Error::unprocessable("Not valid").with_details(json!({ "id": ["must be more than 0"] })));
    }
    if input["id"] == 1 {
        return Err(Error::not_found("No such order"));
    }
    let from = headers.get("x-from").and_then(|v| v.to_str().ok()).unwrap_or("nobody").to_string();
    Ok(Json(json!({ "id": input["id"], "customer_name": from, "books": ["a", "b"], "status": "PAID", "password": "not in the file" })))
}

#[tokio::test]
async fn answers_and_asks() {
    let (_folder, file) = proto();
    let port = free_port();
    serve(App::bare().service(
        Service::new("orders", |messages| {
            messages.prefix("shop.Orders/").group(|messages| {
                messages.answer("Find", find);
                messages.answer("Forget", nothing);
            });
        })
        .transport(Grpc::serve(&file, format!("127.0.0.1:{port}"))),
    ));
    tokio::time::sleep(Duration::from_millis(300)).await;
    let grpc = Grpc::connect(&file, format!("http://127.0.0.1:{port}"));
    let app = App::bare().service(Service::client("orders").transport(grpc)).into_service().unwrap();
    app.scope(async {
        let order: Value = service::ask("shop.Orders/Find", json!({ "id": 9007199254740993i64 })).header("x-from", "Ann").await.unwrap();
        assert_eq!(order, json!({ "id": 9007199254740993i64, "customer_name": "Ann", "books": ["a", "b"], "status": "PAID" }));

        let error = service::ask::<Value>("shop.Orders/Find", json!({ "id": 0 })).await.unwrap_err();
        assert_eq!((error.status().as_u16(), error.message()), (422, "Not valid"));
        assert_eq!(error.details().unwrap()["id"][0], "must be more than 0");
        let error = service::ask::<Value>("shop.Orders/Find", json!({ "id": 1 })).await.unwrap_err();
        assert_eq!((error.status().as_u16(), error.message()), (404, "No such order"));

        let _: Value = service::ask("shop.Orders/Forget", json!({ "id": 2 })).await.unwrap();
        service::emit("shop.Orders/Forget", json!({ "id": 2 })).await.unwrap();

        let error = service::ask::<Value>("shop.Orders/Find", json!({ "id": "seven" })).await.unwrap_err();
        assert!(error.message().contains("does not fit"), "{error}");
        let error = service::ask::<Value>("shop.Orders/Fnd", ()).await.unwrap_err();
        assert!(error.message().contains("it has: shop.Orders/Find"), "{error}");
    })
    .await;

    let grpc = Grpc::connect(&file, format!("http://127.0.0.1:{}", free_port()));
    let app = App::bare().service(Service::client("orders").transport(grpc)).into_service().unwrap();
    let error = app.scope(async { service::ask::<Value>("shop.Orders/Find", json!({ "id": 7 })).await.unwrap_err() }).await;
    assert_eq!(error.status().as_u16(), 503, "{error}");
}

#[tokio::test]
async fn refuses_what_the_file_does_not_have() {
    let (_folder, file) = proto();
    let serve = |name: &'static str| {
        Service::new("orders", move |m| {
            m.answer(name, nothing);
        })
        .transport(Grpc::serve(&file, "127.0.0.1:0"))
    };
    assert!(problem(serve("shop.Orders/Nope")).await.contains("it has: shop.Orders/Find"));
    assert!(problem(serve("shop.Orders/Watch")).await.contains("stream"));
    let event = Service::new("orders", |m| {
        m.on("orders.paid", nothing);
    });
    assert!(problem(event.transport(Grpc::serve(&file, "127.0.0.1:0"))).await.contains("no events"));
    let missing = Service::new("orders", |m| {
        m.answer("shop.Orders/Find", nothing);
    });
    assert!(problem(missing.transport(Grpc::serve("nowhere/orders.proto", "127.0.0.1:0"))).await.contains("nowhere"));
}
