//! The `[deploy]` section of `chyabrung.toml`. Every setting is optional.

use crate::util::CliResult;
use serde::Deserialize;

/// Where the app is deployed to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Target {
    /// Containers on this machine, or an image pushed to a registry
    Docker,
    /// Your own server over SSH: systemd, Nginx and HTTPS
    Vps,
    /// Amazon ECS with a load balancer, HTTPS and auto scaling
    Aws,
    /// Cloudflare Containers behind a Worker
    Cloudflare,
}

impl Target {
    pub fn name(self) -> &'static str {
        match self {
            Target::Docker => "docker",
            Target::Vps => "vps",
            Target::Aws => "aws",
            Target::Cloudflare => "cloudflare",
        }
    }

    /// The app runs on machines whose disk is wiped on every deploy.
    pub fn loses_files(self) -> bool {
        matches!(self, Target::Aws | Target::Cloudflare)
    }
}

/// `[deploy]`
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Deploy {
    /// Used by `chy deploy` without `--target`.
    pub target: Target,
    pub env_file: String,
    /// Releases kept for `chy deploy:rollback`.
    pub keep: usize,
    pub docker: Docker,
    pub vps: Vps,
    pub aws: Aws,
    pub cloudflare: Cloudflare,
}

impl Default for Deploy {
    fn default() -> Self {
        Self {
            target: Target::Docker,
            env_file: ".env.production".into(),
            keep: 5,
            docker: Docker::default(),
            vps: Vps::default(),
            aws: Aws::default(),
            cloudflare: Cloudflare::default(),
        }
    }
}

/// `[deploy.docker]`
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Docker {
    /// Push the image here (e.g. `ghcr.io/me/shop`) instead of starting it.
    pub registry: Option<String>,
}

/// Where the server's binary is compiled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Build {
    Remote,
    Local,
}

/// `[deploy.vps]`
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Vps {
    pub host: String,
    pub user: String,
    pub domain: Option<String>,
    pub email: Option<String>,
    /// The app uses this port and the next one, behind Nginx.
    pub port: u16,
    /// Default: `/opt/<app>`.
    pub path: Option<String>,
    pub build: Build,
    /// Cross-compile target of local builds.
    pub triple: Option<String>,
}

impl Default for Vps {
    fn default() -> Self {
        Self { host: String::new(), user: "root".into(), domain: None, email: None, port: 8000, path: None, build: Build::Remote, triple: None }
    }
}

/// `[deploy.aws]`
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Aws {
    /// Default: the region of the `aws` command line tool.
    pub region: Option<String>,
    pub cpu: String,
    pub memory: String,
    pub min: u32,
    pub max: u32,
    /// Default: the account's default network.
    pub subnets: Vec<String>,
    pub security_groups: Vec<String>,
    /// Role the app itself uses, e.g. to reach S3.
    pub task_role: Option<String>,
}

impl Default for Aws {
    fn default() -> Self {
        Self {
            region: None,
            cpu: "256".into(),
            memory: "512".into(),
            min: 1,
            max: 3,
            subnets: Vec::new(),
            security_groups: Vec::new(),
            task_role: None,
        }
    }
}

/// `[deploy.cloudflare]`
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Cloudflare {
    /// Default: the account `wrangler` is logged in to.
    pub account_id: Option<String>,
    /// Default: a `workers.dev` address.
    pub domain: Option<String>,
    pub instance: String,
    pub instances: u32,
    /// Minutes without a request before a container sleeps.
    pub sleep_after: u32,
}

impl Default for Cloudflare {
    fn default() -> Self {
        Self { account_id: None, domain: None, instance: "basic".into(), instances: 1, sleep_after: 10 }
    }
}

/// Read `[deploy]` from a `chyabrung.toml` table.
pub fn from_table(table: &toml::Table) -> CliResult<Deploy> {
    let Some(value) = table.get("deploy") else { return Ok(Deploy::default()) };
    let mut d: Deploy = value.clone().try_into().map_err(|e: toml::de::Error| format!("[deploy] in chyabrung.toml: {}", e.message()))?;
    d.keep = d.keep.max(2); // the live release and one to go back to
    Ok(d)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> CliResult<Deploy> {
        from_table(&s.parse().unwrap())
    }

    #[test]
    fn everything_is_optional() {
        let d = parse("").unwrap();
        assert_eq!((d.target, d.env_file.as_str(), d.keep), (Target::Docker, ".env.production", 5));
        let d = parse("[deploy]\ntarget = \"vps\"\nkeep = 0\n[deploy.vps]\nhost = \"1.2.3.4\"").unwrap();
        assert_eq!((d.target, d.keep, d.vps.host.as_str(), d.vps.user.as_str()), (Target::Vps, 2, "1.2.3.4", "root"));
    }

    #[test]
    fn typos_are_reported() {
        let e = parse("[deploy]\nhost = \"1.2.3.4\"").unwrap_err();
        assert!(e.contains("host") && e.contains("vps"), "{e}");
        assert!(parse("[deploy]\ntarget = \"heroku\"").unwrap_err().contains("cloudflare"));
    }
}
