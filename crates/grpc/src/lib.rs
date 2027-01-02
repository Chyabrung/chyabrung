//! # chyabrung-grpc
//!
//! Questions between services over gRPC, described by a `.proto` file. See
//! [`Grpc`]. Apps use it as `chyabrung::service::Grpc`.

#![warn(missing_docs)]
#![forbid(unsafe_code)]

use bytes::Bytes;
use chyabrung_core::{Error, Result};
use chyabrung_services::{Inbox, Message, Reply, Transport};
use futures_util::future::BoxFuture;
use http::uri::PathAndQuery;
use prost_reflect::prost::Message as _;
use prost_reflect::{DescriptorPool, DeserializeOptions, DynamicMessage, MessageDescriptor, MethodDescriptor, SerializeOptions};
use std::path::Path;
use std::time::Duration;
use tonic::codec::{Codec, DecodeBuf, Decoder, EncodeBuf, Encoder};
use tonic::metadata::{AsciiMetadataKey, AsciiMetadataValue, BinaryMetadataValue, KeyAndValueRef, MetadataMap};
use tonic::transport::{Channel, ClientTlsConfig, Endpoint};
use tonic::{Code, Request, Response, Status};

/// The whole error, for services that are made with this framework too.
const ERROR: &str = "chy-error-bin";

/// Questions and answers over gRPC, for services in any language that share a
/// `.proto` file. Nothing is generated: the file is read when the app starts,
/// and handlers work with their own types.
///
/// ```no_run
/// # use chyabrung_core::prelude::*;
/// # use chyabrung_grpc::Grpc;
/// # use chyabrung_services::{Service, ServiceApp};
/// # async fn find() -> &'static str { "" }
/// App::new().service(
///     Service::new("orders", |messages| {
///         messages.answer("shop.Orders/Find", find);
///     })
///     .transport(Grpc::serve("proto/orders.proto", "127.0.0.1:50051")),
/// );
/// ```
#[derive(Debug)]
pub struct Grpc {
    proto: Result<DescriptorPool>,
    place: Place,
}

#[derive(Debug)]
enum Place {
    Serve(String),
    Connect(Result<Channel, String>),
}

fn load(proto: &Path) -> Result<DescriptorPool> {
    let fail = |e: &dyn std::fmt::Display| Error::internal(format!("{} can't be read: {e}", proto.display()));
    let folder = proto.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let files = protox::compile([proto], [folder]).map_err(|e| {
        let place = e.file().map(|f| format!(" ({f})")).unwrap_or_default();
        fail(&format!("{e}{place}"))
    })?;
    DescriptorPool::from_file_descriptor_set(files).map_err(|e| fail(&e))
}

impl Grpc {
    /// Answer the methods of a `.proto` file at this address. Other files it
    /// imports are looked up in its folder.
    pub fn serve(proto: impl AsRef<Path>, address: impl Into<String>) -> Self {
        Self { proto: load(proto.as_ref()), place: Place::Serve(address.into()) }
    }

    /// Ask the service at this address, `http://...` or `https://...`.
    pub fn connect(proto: impl AsRef<Path>, url: impl Into<String>) -> Self {
        let url = url.into();
        let connect = || {
            #[allow(deprecated)]
            let _ = rustls::crypto::ring::default_provider().install_default();
            let mut endpoint = Endpoint::from_shared(url.clone())?
                .connect_timeout(Duration::from_secs(5))
                .http2_keep_alive_interval(Duration::from_secs(30));
            if url.starts_with("https://") {
                endpoint = endpoint.tls_config(ClientTlsConfig::new().with_webpki_roots())?;
            }
            Ok(endpoint)
        };
        let place = connect().map_err(|e: tonic::transport::Error| format!("the gRPC address `{url}` can't be used: {e}"));
        // Connects with the first question; `connect_lazy` needs the runtime.
        let place = place.and_then(|endpoint| match tokio::runtime::Handle::try_current() {
            Ok(_) => Ok(endpoint.connect_lazy()),
            Err(_) => Err("make `Grpc::connect` inside `#[tokio::main]`".to_string()),
        });
        Self { proto: load(proto.as_ref()), place: Place::Connect(place) }
    }

    fn proto(&self) -> Result<&DescriptorPool> {
        self.proto.as_ref().map_err(|e| Error::internal(e.message()))
    }

    /// The method called `shop.Orders/Find`.
    fn method(&self, name: &str) -> Result<MethodDescriptor> {
        let proto = self.proto()?;
        let all = || {
            let names: Vec<String> = proto.services().flat_map(|s| s.methods().collect::<Vec<_>>()).map(|m| path(&m)).collect();
            names.join(", ")
        };
        let method = name.rsplit_once('/').and_then(|(service, method)| {
            proto.get_service_by_name(service)?.methods().find(|m| m.name() == method)
        });
        let method = method.ok_or_else(|| Error::internal(format!("the .proto file has no method `{name}`; it has: {}", all())))?;
        if method.is_client_streaming() || method.is_server_streaming() {
            return Err(Error::internal(format!("`{name}` is a stream; only methods with one question and one answer work")));
        }
        Ok(method)
    }
}

fn failed(what: &str, error: impl std::fmt::Display) -> Error {
    Error::unavailable(format!("{what}: {error}"))
}

fn path(method: &MethodDescriptor) -> String {
    format!("{}/{}", method.parent_service().full_name(), method.name())
}

/// JSON to a protobuf message. Fields the `.proto` file does not have are left out.
fn encode(kind: MessageDescriptor, json: &[u8]) -> Result<DynamicMessage, String> {
    let json: &[u8] = if json.is_empty() || json == b"null" { b"{}" } else { json };
    let mut read = serde_json::Deserializer::from_slice(json);
    DynamicMessage::deserialize_with_options(kind, &mut read, &DeserializeOptions::new().deny_unknown_fields(false)).map_err(|e| e.to_string())
}

/// A protobuf message to JSON, with the names as in the `.proto` file.
fn decode(message: &DynamicMessage) -> Result<Bytes, String> {
    let options = SerializeOptions::new().stringify_64_bit_integers(false).use_proto_field_name(true).skip_default_fields(false);
    let mut json = Vec::new();
    message.serialize_with_options(&mut serde_json::Serializer::new(&mut json), &options).map_err(|e| e.to_string())?;
    Ok(json.into())
}

fn code(status: u16) -> Code {
    match status {
        400 | 422 => Code::InvalidArgument,
        401 => Code::Unauthenticated,
        403 => Code::PermissionDenied,
        404 => Code::NotFound,
        409 => Code::AlreadyExists,
        429 => Code::ResourceExhausted,
        501 => Code::Unimplemented,
        503 => Code::Unavailable,
        504 => Code::DeadlineExceeded,
        400..=499 => Code::FailedPrecondition,
        _ => Code::Internal,
    }
}

fn http_status(code: Code) -> u16 {
    match code {
        Code::InvalidArgument | Code::OutOfRange | Code::FailedPrecondition => 400,
        Code::Unauthenticated => 401,
        Code::PermissionDenied => 403,
        Code::NotFound => 404,
        Code::AlreadyExists | Code::Aborted => 409,
        Code::ResourceExhausted => 429,
        Code::Unavailable => 503,
        Code::DeadlineExceeded => 504,
        _ => 502,
    }
}

/// Reads and writes messages of kinds that are known only at run time.
#[derive(Clone)]
struct Kind(MessageDescriptor);

struct Both {
    out: Kind,
    into: Kind,
}

impl Codec for Both {
    type Encode = DynamicMessage;
    type Decode = DynamicMessage;
    type Encoder = Kind;
    type Decoder = Kind;

    fn encoder(&mut self) -> Kind {
        self.out.clone()
    }

    fn decoder(&mut self) -> Kind {
        self.into.clone()
    }
}

impl Encoder for Kind {
    type Item = DynamicMessage;
    type Error = Status;

    fn encode(&mut self, item: DynamicMessage, to: &mut EncodeBuf<'_>) -> Result<(), Status> {
        item.encode(to).map_err(|e| Status::internal(e.to_string()))
    }
}

impl Decoder for Kind {
    type Item = DynamicMessage;
    type Error = Status;

    fn decode(&mut self, from: &mut DecodeBuf<'_>) -> Result<Option<DynamicMessage>, Status> {
        DynamicMessage::decode(self.0.clone(), from).map(Some).map_err(|e| Status::invalid_argument(e.to_string()))
    }
}

/// One method, answered by the inbox.
struct Answers {
    inbox: Inbox,
    method: MethodDescriptor,
}

impl tonic::server::UnaryService<DynamicMessage> for Answers {
    type Response = DynamicMessage;
    type Future = BoxFuture<'static, Result<Response<DynamicMessage>, Status>>;

    fn call(&mut self, req: Request<DynamicMessage>) -> Self::Future {
        let (inbox, method) = (self.inbox.clone(), self.method.clone());
        Box::pin(async move {
            let (headers, _, question) = req.into_parts();
            let data = decode(&question).map_err(Status::invalid_argument)?;
            let mut message = Message::received(path(&method), data);
            for header in headers.iter() {
                if let KeyAndValueRef::Ascii(key, value) = header {
                    if let Ok(value) = value.to_str() {
                        message.headers.insert(key.as_str().to_string(), value.to_string());
                    }
                }
            }
            message.headers.remove("content-type");
            let reply = inbox.answer(message).await;
            if reply.status < 400 {
                let answer = encode(method.output(), &reply.data)
                    .map_err(|e| Status::internal(format!("the answer to `{}` does not fit its .proto file: {e}", path(&method))))?;
                return Ok(Response::new(answer));
            }
            let error = reply.read::<()>(&path(&method)).err();
            let mut headers = MetadataMap::new();
            headers.insert_bin(ERROR, BinaryMetadataValue::from_bytes(&reply.data));
            let text = error.map(|e| e.message().to_string()).unwrap_or_default();
            Err(Status::with_metadata(code(reply.status), text, headers))
        })
    }
}

#[async_trait::async_trait]
impl Transport for Grpc {
    async fn emit(&self, message: Message) -> Result<()> {
        // gRPC knows no events: ask, and leave out the answer.
        self.ask(message.clone()).await?.read::<serde_json::Value>(&message.name).map(|_| ())
    }

    async fn ask(&self, message: Message) -> Result<Reply> {
        let channel = match &self.place {
            Place::Connect(channel) => channel.clone().map_err(Error::internal)?,
            Place::Serve(_) => return Err(Error::internal("this gRPC connection only answers: add one with `Grpc::connect` to ask")),
        };
        let method = self.method(&message.name)?;
        let question = encode(method.input(), &message.data)
            .map_err(|e| Error::internal(format!("the data of `{}` does not fit its .proto file: {e}", message.name)))?;
        let mut req = Request::new(question);
        for (key, value) in &message.headers {
            if let (Ok(key), Ok(value)) = (key.parse::<AsciiMetadataKey>(), value.parse::<AsciiMetadataValue>()) {
                req.metadata_mut().insert(key, value);
            }
        }
        let mut client = tonic::client::Grpc::new(channel);
        client.ready().await.map_err(|e| failed(&format!("no running service answers `{}`", message.name), e))?;
        let path = PathAndQuery::try_from(format!("/{}", message.name)).map_err(Error::from_err)?;
        let codec = Both { out: Kind(method.input()), into: Kind(method.output()) };
        match client.unary(req, path, codec).await {
            Ok(answer) => decode(&answer.into_inner()).map(Reply::ok).map_err(Error::internal),
            Err(status) => {
                if let Some(error) = status.metadata().get_bin(ERROR).and_then(|e| e.to_bytes().ok()) {
                    let number = serde_json::from_slice::<serde_json::Value>(&error).ok().and_then(|e| e["error"]["status"].as_u64());
                    if let Some(number) = number.and_then(|n| u16::try_from(n).ok()) {
                        return Ok(Reply { status: number, data: error });
                    }
                }
                let number = http::StatusCode::from_u16(http_status(status.code())).unwrap_or(http::StatusCode::BAD_GATEWAY);
                Ok(Reply::error(&Error::new(number, status.message())))
            }
        }
    }

    async fn listen(&self, inbox: Inbox) -> Result<()> {
        let Place::Serve(address) = &self.place else {
            return Err(Error::internal("`Grpc::connect` only asks: answer with `Grpc::serve`"));
        };
        let listener = tokio::net::TcpListener::bind(address).await.map_err(|e| failed(&format!("gRPC can't use {address}"), e))?;
        let mut methods = std::collections::HashMap::new();
        for name in inbox.questions() {
            methods.insert(format!("/{name}"), self.method(name)?);
        }
        let methods = std::sync::Arc::new(methods);
        loop {
            let stream = tokio::select! {
                accepted = listener.accept() => match accepted {
                    Ok((stream, _)) => stream,
                    Err(e) => {
                        tracing::warn!("a gRPC connection failed: {e}");
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        continue;
                    }
                },
                () = inbox.stopped() => break,
            };
            let _ = stream.set_nodelay(true);
            let (to, methods) = (inbox.clone(), methods.clone());
            let answer = hyper::service::service_fn(move |req: http::Request<hyper::body::Incoming>| {
                let found = methods.get(req.uri().path()).cloned();
                let inbox = to.clone();
                async move {
                    let Some(method) = found else {
                        let missing = Status::unimplemented(format!("no method `{}`", req.uri().path()));
                        return Ok::<_, std::convert::Infallible>(missing.into_http());
                    };
                    let codec = Both { out: Kind(method.output()), into: Kind(method.input()) };
                    Ok(tonic::server::Grpc::new(codec).unary(Answers { inbox, method }, req).await)
                }
            });
            let to = inbox.clone();
            inbox.spawn(async move {
                let mut http = hyper::server::conn::http2::Builder::new(hyper_util::rt::TokioExecutor::new());
                http.timer(hyper_util::rt::TokioTimer::new()).keep_alive_interval(Duration::from_secs(30));
                let connection = http.serve_connection(hyper_util::rt::TokioIo::new(stream), answer);
                tokio::pin!(connection);
                tokio::select! {
                    _ = &mut connection => return,
                    () = to.stopped() => {}
                }
                connection.as_mut().graceful_shutdown();
                let _ = connection.await;
            });
        }
        inbox.finish().await;
        Ok(())
    }

    fn check(&self, inbox: &Inbox) -> Result<()> {
        if let Some(event) = inbox.events().first() {
            return Err(Error::internal(format!("gRPC has no events, so `messages.on(\"{event}\")` can't work: use `messages.answer`, or a message server")));
        }
        for name in inbox.questions() {
            self.method(name)?;
        }
        Ok(())
    }
}
