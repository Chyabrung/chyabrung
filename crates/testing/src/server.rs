//! The app on a real port, and WebSocket connections to it.

use crate::TestClient;
use futures_util::{SinkExt, StreamExt};
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::net::SocketAddr;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Error as WsError, Message};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

const PATIENCE: Duration = Duration::from_secs(5);

/// The app on a free port of this computer, made by [`TestClient::serve`].
/// It stops when this value is dropped.
#[derive(Debug)]
pub struct TestServer {
    address: SocketAddr,
    task: JoinHandle<()>,
}

impl TestServer {
    /// Where it listens.
    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// The full address of a path: `server.url("/posts")`.
    pub fn url(&self, path: &str) -> String {
        format!("http://localhost:{}{path}", self.address.port())
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl TestClient {
    /// Start the app on a free port, for a test that needs a real connection.
    pub async fn serve(&self) -> TestServer {
        let listener = match tokio::net::TcpListener::bind("127.0.0.1:0").await {
            Ok(listener) => listener,
            Err(e) => panic!("TestClient: can't open a port: {e}"),
        };
        let address = match listener.local_addr() {
            Ok(address) => address,
            Err(e) => panic!("TestClient: the port has no address: {e}"),
        };
        let service = self.svc.clone();
        let task = chyabrung_core::task::spawn(async move {
            if let Err(e) =
                chyabrung_core::app::serve(listener, service, std::future::pending()).await
            {
                eprintln!("TestServer: {}", e.message());
            }
        });
        TestServer { address, task }
    }

    /// Open a WebSocket, with the cookies of this client:
    ///
    /// ```ignore
    /// let mut chat = client.socket("/chat").await;
    /// chat.send("hello").await;
    /// chat.assert_see("hello").await;
    /// ```
    pub async fn socket(&self, path: &str) -> TestSocket {
        let server = self.serve().await;
        let url = format!("ws://{}{path}", server.address());
        let mut request = match url.into_client_request() {
            Ok(request) => request,
            Err(e) => panic!("TestClient: `{path}` is not a valid path: {e}"),
        };
        if let Some(cookies) = self.cookie_header() {
            request.headers_mut().insert(http::header::COOKIE, cookies);
        }
        match tokio_tungstenite::connect_async(request).await {
            Ok((stream, _)) => TestSocket {
                stream,
                _server: server,
            },
            Err(WsError::Http(answer)) => {
                let body = answer
                    .body()
                    .as_deref()
                    .map(String::from_utf8_lossy)
                    .unwrap_or_default();
                panic!(
                    "{path} did not open a WebSocket: {}\n{body}",
                    answer.status()
                )
            }
            Err(e) => panic!("{path} did not open a WebSocket: {e}"),
        }
    }
}

/// An open WebSocket, made by [`TestClient::socket`].
#[derive(Debug)]
pub struct TestSocket {
    stream: WebSocketStream<MaybeTlsStream<TcpStream>>,
    _server: TestServer,
}

impl TestSocket {
    /// Send a text.
    pub async fn send(&mut self, text: &str) {
        if let Err(e) = self.stream.send(Message::Text(text.to_string())).await {
            panic!("the WebSocket can't send {text:?}: {e}");
        }
    }

    /// Send a value as JSON.
    pub async fn send_json(&mut self, value: &impl Serialize) {
        match serde_json::to_string(value) {
            Ok(text) => self.send(&text).await,
            Err(e) => panic!("the value can't be written as JSON: {e}"),
        }
    }

    /// The next message, or `None` when the app closed the connection.
    /// Panics when nothing comes for 5 seconds.
    pub async fn receive(&mut self) -> Option<String> {
        match tokio::time::timeout(PATIENCE, self.next()).await {
            Ok(message) => message,
            Err(_) => panic!("no message came for {PATIENCE:?}"),
        }
    }

    async fn next(&mut self) -> Option<String> {
        loop {
            match self.stream.next().await {
                Some(Ok(Message::Text(text))) => return Some(text),
                Some(Ok(Message::Binary(bytes))) => {
                    return Some(String::from_utf8_lossy(&bytes).into_owned())
                }
                Some(Ok(Message::Close(_)) | Err(_)) | None => return None,
                Some(Ok(_)) => {}
            }
        }
    }

    /// The next message, read as JSON.
    pub async fn receive_json<T: DeserializeOwned>(&mut self) -> T {
        let Some(text) = self.receive().await else {
            panic!("the app closed the WebSocket")
        };
        match serde_json::from_str(&text) {
            Ok(value) => value,
            Err(e) => panic!("the message is not the expected JSON ({e}):\n{text}"),
        }
    }

    /// Wait for a message that contains `text`. Messages before it are skipped.
    pub async fn assert_see(&mut self, text: &str) {
        let mut skipped = Vec::new();
        let end = tokio::time::Instant::now() + PATIENCE;
        loop {
            match tokio::time::timeout_at(end, self.next()).await {
                Ok(Some(message)) if message.contains(text) => return,
                Ok(Some(message)) => skipped.push(message),
                Ok(None) => panic!(
                    "the app closed the WebSocket before {text:?} came; messages: {skipped:?}"
                ),
                Err(_) => {
                    panic!("no message with {text:?} came for {PATIENCE:?}; messages: {skipped:?}")
                }
            }
        }
    }

    /// Assert that the app closes the connection. Messages before that are skipped.
    pub async fn assert_closed(&mut self) {
        while self.receive().await.is_some() {}
    }
}
