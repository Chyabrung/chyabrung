//! Tokens of an OAuth 2.0 server for logging in.

use chyabrung_core::{client, Error, Result};
use serde::Deserialize;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;
use tokio::time::Instant;

/// Gets a token for this program from an OAuth 2.0 server (the client
/// credentials grant) and a new one when it expires:
///
/// ```no_run
/// # use chyabrung_mqtt::{Client, ClientCredentials};
/// # async fn run() -> chyabrung_core::Result<()> {
/// let token = ClientCredentials::new("https://login.example.com/token", "my-app", "secret").scope("mqtt");
/// let client = Client::options("mqtts://broker.example.com").login_with(move || token.login()).connect().await?;
/// # Ok(()) }
/// ```
#[derive(Clone)]
pub struct ClientCredentials {
    url: String,
    id: String,
    secret: String,
    scope: Option<String>,
    token: Arc<Mutex<Option<(String, Instant)>>>,
}

impl std::fmt::Debug for ClientCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientCredentials").field("url", &self.url).field("id", &self.id).finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
struct Answer {
    access_token: String,
    #[serde(default)]
    expires_in: Option<u64>,
}

impl ClientCredentials {
    /// The token address of the login server, and who this program is there.
    pub fn new(token_url: impl Into<String>, client_id: impl Into<String>, client_secret: impl Into<String>) -> Self {
        Self { url: token_url.into(), id: client_id.into(), secret: client_secret.into(), scope: None, token: Arc::default() }
    }

    /// Ask for these permissions.
    pub fn scope(mut self, scope: impl Into<String>) -> Self {
        self.scope = Some(scope.into());
        self
    }

    /// A valid token.
    pub async fn token(&self) -> Result<String> {
        let mut kept = self.token.lock().await;
        if let Some((token, until)) = &*kept {
            if *until > Instant::now() {
                return Ok(token.clone());
            }
        }
        let mut form = vec![("grant_type", "client_credentials"), ("client_id", &self.id), ("client_secret", &self.secret)];
        form.extend(self.scope.as_deref().map(|s| ("scope", s)));
        let failed = |e: String| Error::unavailable(format!("the login server gave no token: {e}"));
        let response = client::post(&self.url).form(form).accept_json().send().await.map_err(|e| failed(e.to_string()))?;
        if !response.successful() {
            return Err(failed(format!("it answered {}", response.status())));
        }
        let answer: Answer = response.json().map_err(|e| failed(e.to_string()))?;
        let life = Duration::from_secs(answer.expires_in.unwrap_or(300));
        *kept = Some((answer.access_token.clone(), Instant::now() + life * 9 / 10));
        Ok(answer.access_token)
    }

    /// The name of this program and a valid token, for `login_with`.
    pub fn login(&self) -> futures_util::future::BoxFuture<'static, Result<(String, String)>> {
        let this = self.clone();
        Box::pin(async move { Ok((this.id.clone(), this.token().await?)) })
    }
}
