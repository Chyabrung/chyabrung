use serde::{Deserialize, Serialize};
use std::fmt;

/// The error type for server functions. It crosses the network, so it is
/// plain data: an HTTP status and a message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerFnError {
    /// HTTP status code.
    pub status: u16,
    /// Human readable message.
    pub message: String,
}

impl ServerFnError {
    /// A 500 error with a message.
    pub fn new(message: impl Into<String>) -> Self {
        Self { status: 500, message: message.into() }
    }
    /// An error with a status.
    pub fn with_status(status: u16, message: impl Into<String>) -> Self {
        Self { status, message: message.into() }
    }
}

impl fmt::Display for ServerFnError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.message, self.status)
    }
}

impl std::error::Error for ServerFnError {}

#[cfg(not(target_arch = "wasm32"))]
impl From<chyabrung_core::Error> for ServerFnError {
    fn from(e: chyabrung_core::Error) -> Self {
        let expose = !e.status().is_server_error() || chyabrung_core::config::is_dev();
        let message = if expose { e.message().to_string() } else { "Internal Server Error".into() };
        Self { status: e.status().as_u16(), message }
    }
}

/// Information passed to `error.rs` pages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageError {
    /// HTTP status code.
    pub status: u16,
    /// Message (redacted for 5xx in production).
    pub message: String,
}
