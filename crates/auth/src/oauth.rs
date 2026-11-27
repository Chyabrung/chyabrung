//! OAuth 2.0 login (authorization code flow with PKCE) for Google and GitHub.
//!
//! ```no_run
//! # use chyabrung_core::prelude::*;
//! # use chyabrung_auth::*;
//! # fn app() -> App {
//! let github = OAuth::github("client-id", "client-secret", "http://localhost:3000/auth/github/callback");
//! App::bare()
//!     .state(github)
//!     .get("/auth/github", |State(gh): State<OAuth>, session: Session| async move { gh.redirect(&session) })
//!     .get("/auth/github/callback", |State(gh): State<OAuth>, session: Session, q: Query<OAuthCallback>| async move {
//!         let user = gh.callback(&session, &q.0).await?;
//!         session.login(&Identity::new(format!("github:{}", user.id)).with_name(user.name.unwrap_or_default()))?;
//!         Ok::<_, Error>(Redirect::to("/"))
//!     })
//! # }
//! ```

use crate::crypto::random_token;
use crate::session::Session;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use chyabrung_core::{Error, IntoResponse, Redirect, Response, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// A provider's endpoints and credentials.
#[derive(Debug, Clone)]
pub struct OAuth {
    /// Provider name (`google`, `github`, ...).
    pub provider: String,
    client_id: String,
    client_secret: String,
    redirect_url: String,
    auth_url: String,
    token_url: String,
    userinfo_url: String,
    scopes: Vec<String>,
    pkce: bool,
    http: reqwest::Client,
}

/// Query parameters on the callback URL.
#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct OAuthCallback {
    /// Authorization code.
    pub code: Option<String>,
    /// The state echoed back.
    pub state: Option<String>,
    /// Error code if the user declined.
    pub error: Option<String>,
}

/// The token response.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct OAuthToken {
    /// Access token.
    pub access_token: String,
    /// Token type (usually `bearer`).
    #[serde(default)]
    pub token_type: Option<String>,
    /// Refresh token, if issued.
    #[serde(default)]
    pub refresh_token: Option<String>,
    /// Lifetime in seconds.
    #[serde(default)]
    pub expires_in: Option<u64>,
}

/// Normalized user profile.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct OAuthUser {
    /// Provider name.
    pub provider: String,
    /// Provider user id.
    pub id: String,
    /// Email, if shared.
    pub email: Option<String>,
    /// Display name.
    pub name: Option<String>,
    /// Avatar URL.
    pub avatar: Option<String>,
    /// The raw profile JSON.
    pub raw: serde_json::Value,
}

impl OAuth {
    /// A custom provider.
    #[allow(clippy::too_many_arguments)]
    pub fn custom(
        provider: &str,
        client_id: &str,
        client_secret: &str,
        redirect_url: &str,
        auth_url: &str,
        token_url: &str,
        userinfo_url: &str,
        scopes: &[&str],
    ) -> Self {
        Self {
            provider: provider.into(),
            client_id: client_id.into(),
            client_secret: client_secret.into(),
            redirect_url: redirect_url.into(),
            auth_url: auth_url.into(),
            token_url: token_url.into(),
            userinfo_url: userinfo_url.into(),
            scopes: scopes.iter().map(|s| s.to_string()).collect(),
            pkce: true,
            http: reqwest::Client::builder()
                .user_agent("chyabrung-oauth")
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
        }
    }

    /// Google (OpenID Connect).
    pub fn google(client_id: &str, client_secret: &str, redirect_url: &str) -> Self {
        Self::custom(
            "google",
            client_id,
            client_secret,
            redirect_url,
            "https://accounts.google.com/o/oauth2/v2/auth",
            "https://oauth2.googleapis.com/token",
            "https://openidconnect.googleapis.com/v1/userinfo",
            &["openid", "email", "profile"],
        )
    }

    /// GitHub.
    pub fn github(client_id: &str, client_secret: &str, redirect_url: &str) -> Self {
        Self::custom(
            "github",
            client_id,
            client_secret,
            redirect_url,
            "https://github.com/login/oauth/authorize",
            "https://github.com/login/oauth/access_token",
            "https://api.github.com/user",
            &["read:user", "user:email"],
        )
    }

    /// Build from env vars `<PROVIDER>_CLIENT_ID`, `<PROVIDER>_CLIENT_SECRET`, `<PROVIDER>_REDIRECT_URL`.
    pub fn from_env(provider: &str) -> Result<Self> {
        chyabrung_core::config::load_dotenv();
        let p = provider.to_ascii_uppercase();
        let get = |k: &str| {
            std::env::var(format!("{p}_{k}")).map_err(|_| Error::internal(format!("Missing env var {p}_{k}")))
        };
        let (id, secret, redirect) = (get("CLIENT_ID")?, get("CLIENT_SECRET")?, get("REDIRECT_URL")?);
        match provider {
            "google" => Ok(Self::google(&id, &secret, &redirect)),
            "github" => Ok(Self::github(&id, &secret, &redirect)),
            other => Err(Error::internal(format!("Unknown OAuth provider `{other}`; use OAuth::custom"))),
        }
    }

    /// Override scopes.
    pub fn scopes(mut self, scopes: &[&str]) -> Self {
        self.scopes = scopes.iter().map(|s| s.to_string()).collect();
        self
    }

    fn key(&self, what: &str) -> String {
        format!("_oauth_{}_{what}", self.provider)
    }

    /// The authorization URL for a given state and PKCE verifier.
    pub fn authorize_url(&self, state: &str, verifier: Option<&str>) -> String {
        let mut params = vec![
            ("client_id", self.client_id.clone()),
            ("redirect_uri", self.redirect_url.clone()),
            ("response_type", "code".to_string()),
            ("scope", self.scopes.join(" ")),
            ("state", state.to_string()),
        ];
        if let Some(v) = verifier {
            let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(v.as_bytes()));
            params.push(("code_challenge", challenge));
            params.push(("code_challenge_method", "S256".into()));
        }
        let qs = serde_urlencoded::to_string(&params).unwrap_or_default();
        format!("{}?{qs}", self.auth_url)
    }

    /// Start login: store state + PKCE verifier in the session and redirect.
    pub fn redirect(&self, session: &Session) -> Response {
        let state = random_token(24);
        let verifier = self.pkce.then(|| random_token(48));
        if session.insert(&self.key("state"), &state).is_err() {
            return Error::internal("Could not store OAuth state").into_response();
        }
        if let Some(v) = &verifier {
            let _ = session.insert(&self.key("verifier"), v);
        }
        Redirect::to(self.authorize_url(&state, verifier.as_deref())).into_response()
    }

    /// Finish login: verify state, exchange the code and fetch the user.
    pub async fn callback(&self, session: &Session, cb: &OAuthCallback) -> Result<OAuthUser> {
        if let Some(e) = &cb.error {
            return Err(Error::unauthorized(format!("OAuth login was not completed: {e}")));
        }
        let expected: Option<String> = session.remove(&self.key("state"));
        let verifier: Option<String> = session.remove(&self.key("verifier"));
        match (&cb.state, &expected) {
            (Some(s), Some(e)) if crate::crypto::constant_time_eq(s, e) => {}
            _ => return Err(Error::unauthorized("Invalid OAuth state (possible CSRF); please try again")),
        }
        let code = cb.code.as_deref().ok_or_else(|| Error::bad_request("Missing OAuth code"))?;
        let token = self.exchange(code, verifier.as_deref()).await?;
        self.user(&token.access_token).await
    }

    /// Exchange an authorization code for a token.
    pub async fn exchange(&self, code: &str, verifier: Option<&str>) -> Result<OAuthToken> {
        let mut form = vec![
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", self.redirect_url.as_str()),
            ("client_id", self.client_id.as_str()),
            ("client_secret", self.client_secret.as_str()),
        ];
        if let Some(v) = verifier {
            form.push(("code_verifier", v));
        }
        let res = self
            .http
            .post(&self.token_url)
            .header("accept", "application/json")
            .form(&form)
            .send()
            .await
            .map_err(|e| Error::new(http::StatusCode::BAD_GATEWAY, format!("OAuth token request failed: {e}")))?;
        let status = res.status();
        let body: serde_json::Value = res.json().await.map_err(|e| {
            Error::new(http::StatusCode::BAD_GATEWAY, format!("OAuth token response was not JSON: {e}"))
        })?;
        if !status.is_success() || body.get("error").is_some() {
            return Err(Error::unauthorized(format!("OAuth code exchange failed: {body}")));
        }
        serde_json::from_value(body)
            .map_err(|e| Error::new(http::StatusCode::BAD_GATEWAY, format!("Unexpected OAuth token response: {e}")))
    }

    /// Fetch and normalize the user profile.
    pub async fn user(&self, access_token: &str) -> Result<OAuthUser> {
        let raw: serde_json::Value = self
            .http
            .get(&self.userinfo_url)
            .bearer_auth(access_token)
            .header("accept", "application/json")
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|e| Error::new(http::StatusCode::BAD_GATEWAY, format!("OAuth profile request failed: {e}")))?
            .json()
            .await
            .map_err(|e| Error::new(http::StatusCode::BAD_GATEWAY, format!("OAuth profile was not JSON: {e}")))?;
        Ok(self.normalize(raw))
    }

    /// Map provider-specific profile JSON to [`OAuthUser`].
    pub fn normalize(&self, raw: serde_json::Value) -> OAuthUser {
        let s = |k: &str| raw.get(k).and_then(|v| v.as_str()).map(str::to_owned);
        let id = raw
            .get("sub")
            .or_else(|| raw.get("id"))
            .map(|v| v.as_str().map(str::to_owned).unwrap_or_else(|| v.to_string()))
            .unwrap_or_default();
        let (name, avatar) = match self.provider.as_str() {
            "github" => (s("name").or_else(|| s("login")), s("avatar_url")),
            _ => (s("name"), s("picture")),
        };
        OAuthUser { provider: self.provider.clone(), id, email: s("email"), name, avatar, raw }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authorize_url_has_pkce_and_state() {
        let g = OAuth::google("cid", "sec", "http://localhost/cb");
        let url = g.authorize_url("xyz", Some("verifier"));
        assert!(url.starts_with("https://accounts.google.com/o/oauth2/v2/auth?"));
        assert!(url.contains("client_id=cid"));
        assert!(url.contains("state=xyz"));
        assert!(url.contains("code_challenge_method=S256"));
        assert!(url.contains("scope=openid+email+profile"));
    }

    #[test]
    fn normalizes_profiles() {
        let gh = OAuth::github("a", "b", "c");
        let u = gh.normalize(serde_json::json!({"id": 42, "login": "octo", "avatar_url": "x"}));
        assert_eq!((u.id.as_str(), u.name.as_deref()), ("42", Some("octo")));
        let g = OAuth::google("a", "b", "c");
        let u = g.normalize(serde_json::json!({"sub": "1", "email": "a@b.c", "picture": "p"}));
        assert_eq!(u.email.as_deref(), Some("a@b.c"));
    }

    #[tokio::test]
    async fn callback_rejects_bad_state() {
        let g = OAuth::github("a", "b", "c");
        let s = Session::new();
        let _ = g.redirect(&s);
        let err = g
            .callback(&s, &OAuthCallback { code: Some("c".into()), state: Some("wrong".into()), error: None })
            .await
            .unwrap_err();
        assert_eq!(err.status().as_u16(), 401);
    }
}
