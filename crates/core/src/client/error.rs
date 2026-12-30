use crate::client::Response;
use std::fmt;

/// Why a request failed.
///
/// ```no_run
/// use chyabrung_core::client::{self as client, Error};
///
/// # async fn run(url: &str) -> chyabrung_core::Result<()> {
/// match client::get(url).ensure_successful().await {
///     Ok(response) => println!("{}", response.text()),
///     Err(Error::Status(response)) if response.status() == 404 => println!("not there"),
///     Err(Error::Connection(error)) if error.is_timeout() => println!("too slow"),
///     Err(error) => return Err(error.into()),
/// }
/// # Ok(()) }
/// ```
///
/// Returned from a handler with `?`, it is logged and answered with a 500.
#[derive(Debug, Clone)]
pub enum Error {
    /// No answer: the server can't be reached, TLS failed, or it took too long.
    Connection(ConnectionError),
    /// The answer was not a 2xx, and the request asked for one with
    /// `ensure_successful` or `retry`.
    Status(Response),
    /// The body is not the JSON that `json()` was asked for.
    Decode(DecodeError),
    /// The request can't be sent as written, such as a URL with a mistake.
    Invalid(InvalidRequest),
}

/// What went wrong while connecting or waiting for the answer.
#[derive(Debug, Clone)]
pub struct ConnectionError {
    message: String,
    timeout: bool,
}

/// Why a body could not be read as JSON.
#[derive(Debug, Clone)]
pub struct DecodeError(String);

/// What is wrong with a request.
#[derive(Debug, Clone)]
pub struct InvalidRequest(String);

impl Error {
    pub(crate) fn connection(message: impl Into<String>) -> Self {
        Error::Connection(ConnectionError { message: message.into(), timeout: false })
    }
    pub(crate) fn timeout(message: impl Into<String>) -> Self {
        Error::Connection(ConnectionError { message: message.into(), timeout: true })
    }
    pub(crate) fn decode(message: impl Into<String>) -> Self {
        Error::Decode(DecodeError(message.into()))
    }
    pub(crate) fn invalid(message: impl Into<String>) -> Self {
        Error::Invalid(InvalidRequest(message.into()))
    }

    /// From the transport. Its own message contains the full URL, which may
    /// hold secrets, so `url` (safe to show) takes its place.
    pub(crate) fn transport(error: reqwest::Error, url: &str) -> Self {
        let error = error.without_url();
        let mut reason = error.to_string();
        let mut source = std::error::Error::source(&error);
        while let Some(s) = source {
            let text = s.to_string();
            if !reason.contains(&text) {
                reason = format!("{reason}: {text}");
            }
            source = s.source();
        }
        let message = format!("The request to {url} failed: {reason}");
        if error.is_builder() {
            Self::invalid(message)
        } else if error.is_timeout() {
            Self::timeout(message)
        } else {
            Self::connection(message)
        }
    }

    /// Whether it took too long.
    pub fn is_timeout(&self) -> bool {
        matches!(self, Error::Connection(e) if e.is_timeout())
    }

    /// The answer, for [`Error::Status`].
    pub fn response(&self) -> Option<&Response> {
        match self {
            Error::Status(r) => Some(r),
            _ => None,
        }
    }
}

impl ConnectionError {
    /// Whether it took too long.
    pub fn is_timeout(&self) -> bool {
        self.timeout
    }
}

impl fmt::Display for ConnectionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl fmt::Display for InvalidRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Connection(e) => e.fmt(f),
            Error::Decode(e) => e.fmt(f),
            Error::Invalid(e) => e.fmt(f),
            Error::Status(r) => {
                write!(f, "{} answered {}", r.shown_url(), r.status())?;
                match r.excerpt() {
                    body if body.is_empty() => Ok(()),
                    body => write!(f, ": {body}"),
                }
            }
        }
    }
}

impl std::error::Error for Error {}
