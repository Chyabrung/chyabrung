//! Requests to other services and APIs, with timeouts, retries, streaming
//! and fakes for tests:
//!
//! ```no_run
//! use chyabrung_core::client;
//! use chyabrung_core::prelude::*;
//!
//! #[derive(Deserialize)]
//! struct GitHubUser { login: String }
//!
//! # async fn run() -> Result<()> {
//! let user: GitHubUser = client::get("https://api.github.com/users/octocat").await?.json()?;
//!
//! let response = client::post("https://api.example.com/orders")
//!     .token("secret")
//!     .json([1, 2, 3])
//!     .retry(3, 200.milliseconds())
//!     .await?;
//! # Ok(()) }
//! ```
//!
//! Awaiting a request sends it and reads the whole answer. An answer such as
//! 404 or 500 is not an error by itself: look at [`Response::status`], or add
//! [`ensure_successful`](PendingRequest::ensure_successful) to the request.
//!
//! In tests, [`fake`] answers requests without using the network.

mod body;
mod error;
mod events;
mod fake;
mod request;
mod response;
mod send;
mod settings;
mod url;

pub use body::{Attachment, SentFile};
pub use error::{ConnectionError, DecodeError, Error, InvalidRequest};
pub use events::{Events, ServerEvent};
pub use fake::{
    failed_connection, fake, response, sequence, FailedConnection, Fake, FakeReply, FakeResponse, IntoFakeReply, Request, Sequence,
};
pub use request::{Backoff, PendingRequest};
pub use reqwest;
pub use response::{Chunks, Response, StreamedResponse};
pub use settings::Client;

macro_rules! verbs {
    ($($name:ident $doc:literal),*) => {$(
        #[doc = $doc]
        pub fn $name(url: impl Into<String>) -> PendingRequest {
            PendingRequest::new(None).$name(url)
        }
    )*};
}

verbs! {
    get "A `GET` request: `client::get(\"https://api.example.com/users\").await?`.",
    post "A `POST` request: `client::post(url).json(&order).await?`.",
    put "A `PUT` request.",
    patch "A `PATCH` request.",
    delete "A `DELETE` request.",
    head "A `HEAD` request: only the status and headers of a `GET`."
}

/// A reusable starting point for requests to one service:
///
/// ```no_run
/// # use chyabrung_core::client;
/// # async fn run(token: &str) -> chyabrung_core::Result<()> {
/// let github = client::base_url("https://api.github.com").token(token).accept_json().ensure_successful();
///
/// let me = github.get("/user").await?;
/// let repos = github.get("/user/repos").query([("sort", "updated")]).await?;
/// # Ok(()) }
/// ```
pub fn base_url(url: impl Into<String>) -> PendingRequest {
    PendingRequest::new(None).base_url(url)
}
