//! Connections: TCP, TLS and WebSockets, all as one stream of bytes.

use crate::packet::{decode, Packet, Reason, Version};
use crate::url::Address;
use bytes::{Buf, Bytes, BytesMut};
use chyabrung_core::{Error, Result};
use futures_util::{Sink, Stream};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, CertificateRevocationListDer, PrivateKeyDer, ServerName};
use rustls::server::WebPkiClientVerifier;
use rustls::{ClientConfig, RootCertStore, ServerConfig};
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{ready, Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::{self, protocol::WebSocketConfig, Message};
use tokio_tungstenite::WebSocketStream;

pub(crate) trait Io: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Io for T {}
pub(crate) type Wire = Box<dyn Io>;

/// Certificates for encrypted connections, from PEM files.
///
/// For a broker: its own certificate and key. With [`Tls::client_ca`], devices
/// must show a certificate too. For a client: [`Tls::trust`] a private
/// authority, and show a certificate with [`Tls::certificate`].
#[derive(Debug, Clone, Default)]
pub struct Tls {
    certificate: Option<(PathBuf, PathBuf)>,
    trusted: Option<PathBuf>,
    clients: Option<PathBuf>,
    clients_optional: bool,
    revoked: Vec<PathBuf>,
}

fn pem<T: PemObject>(path: &Path) -> Result<Vec<T>> {
    let broken = |e: &dyn fmt::Display| Error::internal(format!("the file {} can't be used for TLS: {e}", path.display()));
    let data = std::fs::read(path).map_err(|e| broken(&e))?;
    let all: Vec<T> = T::pem_slice_iter(&data).collect::<Result<_, _>>().map_err(|e| broken(&e))?;
    match all.is_empty() {
        true => Err(broken(&"it holds nothing of the kind that is needed (PEM)")),
        false => Ok(all),
    }
}

fn authority(path: &Path) -> Result<RootCertStore> {
    let mut roots = RootCertStore::empty();
    for certificate in pem::<CertificateDer<'static>>(path)? {
        roots.add(certificate).map_err(|e| Error::internal(format!("the certificate in {} can't be used: {e}", path.display())))?;
    }
    Ok(roots)
}

#[allow(deprecated)]
fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

type Identity = (Vec<CertificateDer<'static>>, PrivateKeyDer<'static>);

impl Tls {
    /// No certificates: trusts the authorities this computer trusts.
    pub fn new() -> Self {
        Self::default()
    }

    /// Show this certificate. `certificate` holds the whole chain.
    pub fn certificate(mut self, certificate: impl Into<PathBuf>, key: impl Into<PathBuf>) -> Self {
        self.certificate = Some((certificate.into(), key.into()));
        self
    }

    /// For a client: trust only servers with a certificate of this authority.
    pub fn trust(mut self, authority: impl Into<PathBuf>) -> Self {
        self.trusted = Some(authority.into());
        self
    }

    /// For a broker: let in only clients with a certificate of this authority.
    pub fn client_ca(mut self, authority: impl Into<PathBuf>) -> Self {
        self.clients = Some(authority.into());
        self
    }

    /// With [`Tls::client_ca`]: clients without a certificate may try to log in another way.
    pub fn client_certificate_optional(mut self) -> Self {
        self.clients_optional = true;
        self
    }

    /// Refuse the client certificates on this revocation list (PEM).
    pub fn revoked(mut self, list: impl Into<PathBuf>) -> Self {
        self.revoked.push(list.into());
        self
    }

    fn identity(&self) -> Result<Option<Identity>> {
        let Some((certificate, key)) = &self.certificate else { return Ok(None) };
        let key = pem::<PrivateKeyDer<'static>>(key)?.remove(0);
        Ok(Some((pem(certificate)?, key)))
    }

    pub(crate) fn for_client(&self) -> Result<Arc<ClientConfig>> {
        let roots = match &self.trusted {
            Some(path) => authority(path)?,
            None => {
                let mut roots = RootCertStore::empty();
                roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
                roots
            }
        };
        let config = ClientConfig::builder_with_provider(provider());
        let config = config.with_safe_default_protocol_versions().map_err(Error::from_err)?.with_root_certificates(roots);
        let config = match self.identity()? {
            Some((chain, key)) => config.with_client_auth_cert(chain, key).map_err(Error::from_err)?,
            None => config.with_no_client_auth(),
        };
        Ok(Arc::new(config))
    }

    pub(crate) fn for_server(&self) -> Result<Arc<ServerConfig>> {
        let Some((chain, key)) = self.identity()? else {
            return Err(Error::internal("an encrypted broker needs its certificate: `Tls::new().certificate(\"broker.pem\", \"broker.key\")`"));
        };
        let provider = provider();
        let config = ServerConfig::builder_with_provider(provider.clone()).with_safe_default_protocol_versions().map_err(Error::from_err)?;
        let config = match &self.clients {
            Some(path) => {
                let mut lists = Vec::new();
                for list in &self.revoked {
                    lists.extend(pem::<CertificateRevocationListDer<'static>>(list)?);
                }
                let mut verifier = WebPkiClientVerifier::builder_with_provider(Arc::new(authority(path)?), provider).with_crls(lists);
                if self.clients_optional {
                    verifier = verifier.allow_unauthenticated();
                }
                config.with_client_cert_verifier(verifier.build().map_err(Error::from_err)?)
            }
            None => config.with_no_client_auth(),
        };
        config.with_single_cert(chain, key).map(Arc::new).map_err(|e| Error::internal(format!("the broker's certificate can't be used: {e}")))
    }
}

/// The certificate a client showed.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Certificate {
    /// Its common name (CN), such as the name of a device.
    pub name: String,
    /// Its serial number, in hex.
    pub serial: String,
    /// The SHA-256 of the certificate, in hex.
    pub fingerprint: String,
}

impl Certificate {
    pub(crate) fn read(der: &[u8]) -> Option<Self> {
        use sha2::Digest;
        let (_, parsed) = x509_parser::parse_x509_certificate(der).ok()?;
        let name = parsed.subject().iter_common_name().next().and_then(|n| n.as_str().ok()).unwrap_or_default().to_string();
        let fingerprint = sha2::Sha256::digest(der).iter().map(|b| format!("{b:02x}")).collect();
        Some(Self { name, serial: parsed.raw_serial_as_string().replace(':', ""), fingerprint })
    }
}

fn config(largest: usize) -> WebSocketConfig {
    WebSocketConfig { max_message_size: Some(largest), max_frame_size: Some(largest), ..Default::default() }
}

/// The largest WebSocket message. An MQTT packet may take several.
const LARGEST_FRAME: usize = 1024 * 1024;

/// Open a connection to a server.
pub(crate) async fn dial(address: &Address, tls: &Tls) -> Result<Wire> {
    let failed = |e: &dyn fmt::Display| Error::unavailable(format!("can't connect to the MQTT server {address}: {e}"));
    let stream = TcpStream::connect((address.host.as_str(), address.port)).await.map_err(|e| failed(&e))?;
    let _ = stream.set_nodelay(true);
    let stream: Wire = match address.encrypted {
        true => {
            let name = ServerName::try_from(address.host.clone()).map_err(|e| failed(&e))?;
            let tls = tls.clone();
            let config = tokio::task::spawn_blocking(move || tls.for_client()).await.map_err(Error::from_err)??;
            let connector = tokio_rustls::TlsConnector::from(config);
            Box::new(connector.connect(name, stream).await.map_err(|e| failed(&e))?)
        }
        false => Box::new(stream),
    };
    let Some(path) = &address.web else { return Ok(stream) };
    use tungstenite::client::IntoClientRequest;
    let scheme = if address.encrypted { "wss" } else { "ws" };
    let mut request = format!("{scheme}://{address}{path}").into_client_request().map_err(|e| failed(&e))?;
    request.headers_mut().insert("sec-websocket-protocol", http::HeaderValue::from_static("mqtt"));
    let (socket, _) = tokio_tungstenite::client_async_with_config(request, stream, Some(config(LARGEST_FRAME))).await.map_err(|e| failed(&e))?;
    Ok(Box::new(Socket::new(socket)))
}

/// Accept a WebSocket from a client. Browsers say which page opened it:
/// `allowed` decides.
#[allow(clippy::result_large_err)]
pub(crate) async fn accept_web(stream: Wire, allowed: impl Fn(&str, &str) -> bool + Send + Sync + Unpin) -> Result<Wire, tungstenite::Error> {
    use tungstenite::handshake::server::{ErrorResponse, Request, Response};
    let text = |request: &Request, name: &str| request.headers().get(name).and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
    #[allow(clippy::result_large_err)]
    let check = |request: &Request, mut response: Response| -> Result<Response, ErrorResponse> {
        let refuse = |status: u16, why: &str| {
            let mut refused = ErrorResponse::new(Some(why.to_string()));
            *refused.status_mut() = http::StatusCode::from_u16(status).unwrap_or(http::StatusCode::BAD_REQUEST);
            refused
        };
        let origin = text(request, "origin");
        if !origin.is_empty() && !allowed(&origin, &text(request, "host")) {
            return Err(refuse(403, "pages of this site may not connect"));
        }
        let protocols = text(request, "sec-websocket-protocol");
        let Some(protocol) = ["mqtt", "mqttv3.1"].into_iter().find(|p| protocols.split(',').any(|q| q.trim() == *p)) else {
            return Err(refuse(400, "this WebSocket speaks `mqtt`"));
        };
        response.headers_mut().insert("sec-websocket-protocol", http::HeaderValue::from_static(protocol));
        Ok(response)
    };
    let socket = tokio_tungstenite::accept_hdr_async_with_config(stream, check, Some(config(LARGEST_FRAME))).await?;
    Ok(Box::new(Socket::new(socket)))
}

/// A WebSocket as a stream of bytes.
struct Socket<S> {
    inner: WebSocketStream<S>,
    read: Bytes,
}

impl<S: AsyncRead + AsyncWrite + Unpin> Socket<S> {
    fn new(inner: WebSocketStream<S>) -> Self {
        Self { inner, read: Bytes::new() }
    }
}

fn broken(error: tungstenite::Error) -> io::Error {
    match error {
        tungstenite::Error::Io(e) => e,
        tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed => io::ErrorKind::BrokenPipe.into(),
        e => io::Error::other(e),
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> AsyncRead for Socket<S> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, to: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        while self.read.is_empty() {
            match ready!(Pin::new(&mut self.inner).poll_next(cx)) {
                Some(Ok(Message::Binary(data))) => self.read = data.into(),
                Some(Ok(Message::Close(_))) | None => return Poll::Ready(Ok(())),
                Some(Ok(Message::Text(_))) => return Poll::Ready(Err(io::Error::other("MQTT over WebSockets is binary, not text"))),
                Some(Ok(_)) => {}
                Some(Err(tungstenite::Error::ConnectionClosed)) => return Poll::Ready(Ok(())),
                Some(Err(e)) => return Poll::Ready(Err(broken(e))),
            }
        }
        let len = self.read.len().min(to.remaining());
        to.put_slice(&self.read[..len]);
        self.read.advance(len);
        Poll::Ready(Ok(()))
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> AsyncWrite for Socket<S> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, data: &[u8]) -> Poll<io::Result<usize>> {
        ready!(Pin::new(&mut self.inner).poll_ready(cx)).map_err(broken)?;
        let len = data.len().min(64 * 1024);
        Pin::new(&mut self.inner).start_send(Message::Binary(data[..len].to_vec())).map_err(broken)?;
        Poll::Ready(Ok(len))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx).map_err(broken)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match ready!(Pin::new(&mut self.inner).poll_close(cx)) {
            Ok(()) | Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => Poll::Ready(Ok(())),
            Err(e) => Poll::Ready(Err(broken(e))),
        }
    }
}

/// An accepted WebSocket of the app itself as a stream of bytes.
pub(crate) fn from_app_socket(mut socket: chyabrung_ws::WebSocket) -> Wire {
    let (ours, theirs) = tokio::io::duplex(64 * 1024);
    tokio::spawn(async move {
        let (mut read, mut write) = tokio::io::split(ours);
        let mut buffer = BytesMut::new();
        loop {
            tokio::select! {
                message = socket.recv() => match message {
                    Some(Ok(Message::Binary(data))) => {
                        // A reader that is busy holds up only its own socket.
                        if tokio::io::AsyncWriteExt::write_all(&mut write, &data).await.is_err() { break }
                    }
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                    _ => break,
                },
                got = read.read_buf(&mut buffer) => match got {
                    Ok(n) if n > 0 => {
                        let sent = tokio::time::timeout(Duration::from_secs(30), socket.send(Message::Binary(buffer.split().to_vec()))).await;
                        if !matches!(sent, Ok(Ok(()))) { break }
                    }
                    _ => break,
                },
            }
        }
        let _ = tokio::time::timeout(Duration::from_secs(5), socket.close()).await;
    });
    Box::new(theirs)
}

/// Why no more packets come.
#[derive(Debug)]
pub(crate) enum End {
    Closed,
    Broken(io::Error),
    Refused(Reason, &'static str),
}

impl fmt::Display for End {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Closed => f.write_str("the connection was closed"),
            Self::Broken(e) => write!(f, "the connection broke: {e}"),
            Self::Refused(reason, why) => write!(f, "{}: {why}", reason.text()),
        }
    }
}

/// Takes packets from a stream. Dropping [`Reader::next`] half way loses nothing.
pub(crate) struct Reader<R> {
    from: R,
    buffer: BytesMut,
    pub version: Version,
    pub largest: usize,
}

impl<R: AsyncRead + Unpin> Reader<R> {
    pub(crate) fn new(from: R, version: Version, largest: usize) -> Self {
        Self { from, buffer: BytesMut::new(), version, largest }
    }

    pub(crate) fn into_inner(self) -> R {
        self.from
    }

    pub(crate) async fn next(&mut self) -> Result<Packet, End> {
        loop {
            match decode(&mut self.buffer, self.version, self.largest) {
                Ok(Some(packet)) => return Ok(packet),
                Ok(None) => {}
                Err(e) => return Err(End::Refused(e.0, e.1)),
            }
            // Room grows with what really arrives, not with what was announced.
            self.buffer.reserve(8 * 1024);
            match self.from.read_buf(&mut self.buffer).await {
                Ok(0) => return Err(End::Closed),
                Ok(_) => {}
                Err(e) => return Err(End::Broken(e)),
            }
        }
    }
}
