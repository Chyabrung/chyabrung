//! WebSockets on a real server.

use chyabrung_core::prelude::*;
use chyabrung_ws::{Message, WebSocketUpgrade};
use futures_util::{SinkExt, StreamExt};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[derive(Clone)]
struct Counter(u32);

#[tokio::test]
async fn echoes_and_refuses_other_sites() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let svc = App::bare()
        .state(Counter(7))
        .routes(|route| {
            route.get("/ws", |ws: WebSocketUpgrade| async move {
                ws.on_upgrade(|mut socket| async move {
                    while let Some(Ok(msg)) = socket.recv().await {
                        if let Message::Text(t) = msg {
                            // The app's state is there, as in a request.
                            let Counter(n) = chyabrung_core::extract::current_state::<Counter>().unwrap();
                            if socket.send_text(format!("echo:{t}{n}")).await.is_err() {
                                break;
                            }
                        }
                    }
                })
            });
        })
        .into_service()
        .unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(chyabrung_core::serve(listener, svc, async {
        let _ = rx.await;
    }));

    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws")).await.unwrap();
    ws.send(tokio_tungstenite::tungstenite::Message::Text("ping".into())).await.unwrap();
    let reply = ws.next().await.unwrap().unwrap();
    assert_eq!(reply.into_text().unwrap(), "echo:ping7");
    drop(ws);

    // A page on another site may not open the socket (cookies would be sent).
    let upgrade = |origin: &str| {
        format!(
            "GET /ws HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nOrigin: {origin}\r\n\r\n",
            addr.port()
        )
    };
    for (origin, status) in [("https://evil.example", "403"), ("http://127.0.0.1:5173", "101")] {
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        s.write_all(upgrade(origin).as_bytes()).await.unwrap();
        let mut head = [0u8; 12];
        s.read_exact(&mut head).await.unwrap();
        assert_eq!(&head[9..12], status.as_bytes(), "Origin {origin}");
    }

    tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), server).await.unwrap().unwrap().unwrap();
}
