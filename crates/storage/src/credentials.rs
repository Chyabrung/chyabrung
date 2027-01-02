//! Where the keys for an S3 disk come from.

use crate::sigv4::Credentials;
use chyabrung_core::{duration::DurationExt, now, time::Timestamp};
use chyabrung_core::config::env_value;
use chyabrung_core::{Error, Result};
use serde::Deserialize;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;

/// Keys given in the configuration, or found where AWS puts them:
/// environment variables, `~/.aws/credentials`, an ECS task role, an EC2
/// instance role.
#[derive(Clone)]
pub(crate) enum Provider {
    Fixed(Credentials),
    Found { region: String, cache: Arc<Mutex<Option<Keys>>> },
}

#[derive(Clone)]
pub(crate) struct Keys {
    access_key: String,
    secret_key: String,
    token: Option<String>,
    expires: Option<Timestamp>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RoleKeys {
    access_key_id: String,
    secret_access_key: String,
    token: String,
    expiration: Timestamp,
}

impl From<RoleKeys> for Keys {
    fn from(k: RoleKeys) -> Self {
        Keys { access_key: k.access_key_id, secret_key: k.secret_access_key, token: Some(k.token), expires: Some(k.expiration) }
    }
}

impl Provider {
    pub fn new(region: &str, keys: Option<(String, String)>) -> Self {
        match keys {
            Some((access_key, secret_key)) => Provider::Fixed(Credentials {
                access_key,
                secret_key,
                region: region.into(),
                service: "s3".into(),
                token: None,
            }),
            None => Provider::Found { region: region.into(), cache: Arc::default() },
        }
    }

    pub async fn get(&self) -> Result<Credentials> {
        let (region, cache) = match self {
            Provider::Fixed(c) => return Ok(c.clone()),
            Provider::Found { region, cache } => (region, cache),
        };
        let mut cached = cache.lock().await;
        // Role keys are replaced before they run out.
        let fresh = |k: &Keys| k.expires.is_none_or_after(now().plus(5.minutes()).timestamp());
        let keys = match cached.as_ref().filter(|k| fresh(k)) {
            Some(k) => k.clone(),
            None => match find().await {
                Ok(k) => cached.insert(k).clone(),
                // The old keys work a little longer than they are `fresh`.
                Err(e) => match cached.as_ref().filter(|k| k.expires.is_none_or_after(now().timestamp())) {
                    Some(k) => {
                        tracing::warn!("could not get new keys for the s3 disk: {}", e.message());
                        k.clone()
                    }
                    None => return Err(e),
                },
            },
        };
        Ok(Credentials {
            access_key: keys.access_key,
            secret_key: keys.secret_key,
            region: region.clone(),
            service: "s3".into(),
            token: keys.token,
        })
    }
}

trait Expiry {
    fn is_none_or_after(&self, t: Timestamp) -> bool;
}
impl Expiry for Option<Timestamp> {
    fn is_none_or_after(&self, t: Timestamp) -> bool {
        match self {
            Some(e) => *e > t,
            None => true,
        }
    }
}

async fn find() -> Result<Keys> {
    if let (Some(access_key), Some(secret_key)) = (env_value("AWS_ACCESS_KEY_ID"), env_value("AWS_SECRET_ACCESS_KEY")) {
        return Ok(Keys { access_key, secret_key, token: env_value("AWS_SESSION_TOKEN"), expires: None });
    }
    if let Some(k) = shared_file() {
        return Ok(k);
    }
    let http = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(1))
        .timeout(Duration::from_secs(5))
        .no_proxy()
        .build()
        .map_err(Error::from_err)?;
    let role = match container_url() {
        Some(url) => container_role(&http, &url).await,
        None if env_value("AWS_EC2_METADATA_DISABLED").is_some_and(|v| v.eq_ignore_ascii_case("true")) => None,
        None => instance_role(&http).await,
    };
    role.map(Keys::from).ok_or_else(|| {
        Error::internal("The s3 disk has no credentials: set AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY in .env, or run with an AWS role")
    })
}

fn shared_file() -> Option<Keys> {
    let path = env_value("AWS_SHARED_CREDENTIALS_FILE").map(std::path::PathBuf::from).or_else(|| {
        let home = env_value("HOME").or_else(|| env_value("USERPROFILE"))?;
        Some(std::path::Path::new(&home).join(".aws").join("credentials"))
    })?;
    let profile = env_value("AWS_PROFILE").unwrap_or_else(|| "default".into());
    parse_profile(&std::fs::read_to_string(path).ok()?, &profile)
}

fn parse_profile(file: &str, profile: &str) -> Option<Keys> {
    let mut inside = false;
    let (mut access, mut secret, mut token) = (None, None, None);
    for line in file.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            inside = name.trim() == profile;
        } else if let (true, Some((k, v))) = (inside, line.split_once('=')) {
            let v = Some(v.trim().to_string());
            match k.trim() {
                "aws_access_key_id" => access = v,
                "aws_secret_access_key" => secret = v,
                "aws_session_token" => token = v,
                _ => {}
            }
        }
    }
    Some(Keys { access_key: access?, secret_key: secret?, token, expires: None })
}

fn container_url() -> Option<String> {
    env_value("AWS_CONTAINER_CREDENTIALS_RELATIVE_URI")
        .map(|path| format!("http://169.254.170.2{path}"))
        .or_else(|| env_value("AWS_CONTAINER_CREDENTIALS_FULL_URI"))
}

async fn container_role(http: &reqwest::Client, url: &str) -> Option<RoleKeys> {
    let token = env_value("AWS_CONTAINER_AUTHORIZATION_TOKEN").or_else(|| {
        let file = env_value("AWS_CONTAINER_AUTHORIZATION_TOKEN_FILE")?;
        Some(std::fs::read_to_string(file).ok()?.trim().to_string())
    });
    let mut req = http.get(url);
    if let Some(t) = token {
        req = req.header("authorization", t);
    }
    req.send().await.ok()?.error_for_status().ok()?.json().await.ok()
}

async fn instance_role(http: &reqwest::Client) -> Option<RoleKeys> {
    const BASE: &str = "http://169.254.169.254/latest";
    let token = http.put(format!("{BASE}/api/token")).header("x-aws-ec2-metadata-token-ttl-seconds", "300").send().await.ok()?;
    let token = token.error_for_status().ok()?.text().await.ok()?;
    let get = |path: String| {
        let req = http.get(format!("{BASE}/meta-data/iam/security-credentials/{path}")).header("x-aws-ec2-metadata-token", &token);
        async move { req.send().await.ok()?.error_for_status().ok() }
    };
    let role = get(String::new()).await?.text().await.ok()?;
    get(role.lines().next()?.trim().to_string()).await?.json().await.ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_profile() {
        let file = "[default]\naws_access_key_id = A\naws_secret_access_key = B\n\n[work]\naws_access_key_id=C\naws_secret_access_key=D=\naws_session_token=T\n";
        let k = parse_profile(file, "work").unwrap();
        assert_eq!((k.access_key.as_str(), k.secret_key.as_str(), k.token.as_deref()), ("C", "D=", Some("T")));
        assert_eq!(parse_profile(file, "default").unwrap().access_key, "A");
        assert!(parse_profile(file, "nope").is_none());
    }
}
