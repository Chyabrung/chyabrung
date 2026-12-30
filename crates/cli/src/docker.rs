//! `chy docker`: write a multi-stage Dockerfile, `.dockerignore` and a
//! `docker-compose.yml` that runs the app with the services it uses.

use crate::util::{ok, CliResult};
use std::path::Path;
use std::process::Command;

/// Pinned Tailwind standalone CLI used when the app has `style/app.css`.
const TAILWIND_VERSION: &str = "v4.1.13";
/// Node.js that builds the React components.
const NODE_VERSION: &str = "24";
/// Port the app listens on inside the container.
const PORT: u16 = 8000;

/// What the generated files need to know about the app.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    /// Package (and binary) name.
    pub app: String,
    /// `rust:<version>-slim-bookworm` tag.
    pub rust_version: String,
    /// Build Tailwind CSS from `style/app.css`.
    pub css: bool,
    /// The views have Rust scripts, compiled by `chy`.
    pub scripts: bool,
    /// The app has React components, built by `chy` with Node.js.
    pub react: bool,
    /// Pass `--locked` (a `Cargo.lock` exists).
    pub locked: bool,
    /// Database driver of the app.
    pub database: Database,
    /// Start Redis and keep the cache there.
    pub redis: bool,
    /// Cargo settings of the release build.
    pub profile: &'static [(&'static str, &'static str)],
}

/// The database `docker-compose.yml` sets up when `DATABASE_URL` is not set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Database {
    /// A PostgreSQL container.
    Postgres,
    /// A file in the `storage` volume.
    Sqlite,
    /// None: the app connects to its own server.
    External,
    /// The app has no database.
    None,
}

/// Fail unless the app can be built from a copy of its own folder.
pub fn check_standalone(cargo: &str) -> CliResult {
    if cargo.contains("workspace = true") {
        return Err("this crate inherits from a parent workspace, so it can't be built from its own folder. Use a standalone app like the ones `chy new` creates".into());
    }
    let table: toml::Table = cargo.parse().map_err(|e| format!("Cargo.toml: {e}"))?;
    let outside = |section: &str| {
        let deps = table.get(section).and_then(|d| d.as_table()).into_iter().flatten();
        deps.filter_map(|(name, d)| {
            let path = d.get("path")?.as_str()?;
            (path.starts_with("..") || Path::new(path).is_absolute() || path.contains(':')).then(|| name.clone())
        })
        .collect::<Vec<_>>()
    };
    let names = [outside("dependencies"), outside("build-dependencies"), outside("dev-dependencies")].concat();
    if names.is_empty() {
        return Ok(());
    }
    Err(format!("{} in Cargo.toml: a `path` outside this folder can't be built elsewhere. Use versions from crates.io", names.join(", ")))
}

/// `chy docker`
pub fn run(force: bool) -> CliResult {
    let files = files()?;
    // Check all first so nothing is half-written.
    let existing: Vec<&str> = files.iter().map(|(p, _)| *p).filter(|p| Path::new(p).exists()).collect();
    if !existing.is_empty() && !force {
        return Err(format!("{} already exist{} (use --force to overwrite)", existing.join(", "), if existing.len() == 1 { "s" } else { "" }));
    }
    for (path, content) in files {
        write(path, &content)?;
    }
    println!("  next: chy deploy   (then open http://localhost:{PORT})");
    Ok(())
}

/// Write the files that are missing. Existing ones may be edited by hand.
pub fn write_missing() -> CliResult {
    for (path, content) in files()? {
        if !Path::new(path).exists() {
            write(path, &content)?;
        }
    }
    Ok(())
}

fn write(path: &str, content: &str) -> CliResult {
    std::fs::write(path, content).map_err(|e| format!("cannot write {path}: {e}"))?;
    ok(&format!("wrote {path}"));
    Ok(())
}

/// The generated files, as `(path, content)`.
pub fn files() -> CliResult<[(&'static str, String); 3]> {
    let cargo = std::fs::read_to_string("Cargo.toml").map_err(|_| "no Cargo.toml here — run inside a Chyabrung app".to_string())?;
    check_standalone(&cargo)?;
    let plan = plan(&cargo)?;
    Ok([("Dockerfile", dockerfile(&plan)), (".dockerignore", dockerignore().to_string()), ("docker-compose.yml", compose(&plan))])
}

fn plan(cargo: &str) -> CliResult<Plan> {
    let features = crate::util::features(cargo);
    let on = |f: &str| features.iter().any(|x| x == f);
    Ok(Plan {
        app: crate::util::package_name()?,
        rust_version: rust_version().unwrap_or_else(|| "1".into()),
        css: Path::new("style/app.css").exists(),
        scripts: crate::scripts::used(),
        react: crate::react::used(),
        locked: Path::new("Cargo.lock").exists(),
        database: match () {
            _ if on("postgres") => Database::Postgres,
            _ if on("sqlite") => Database::Sqlite,
            _ if on("mysql") => Database::External,
            _ => Database::None,
        },
        redis: on("redis"),
        profile: crate::util::release_profile(cargo),
    })
}

/// `rustc 1.99.0 (...)` → `1.99`.
fn rust_version() -> Option<String> {
    let out = Command::new("rustc").arg("--version").output().ok()?;
    parse_rust_version(&String::from_utf8_lossy(&out.stdout))
}

fn parse_rust_version(s: &str) -> Option<String> {
    let v = s.split_whitespace().nth(1)?;
    if v.contains('-') {
        return None; // nightly/beta: no matching official image
    }
    let mut parts = v.split('.');
    Some(format!("{}.{}", parts.next()?, parts.next()?))
}

/// The Dockerfile.
pub fn dockerfile(p: &Plan) -> String {
    let locked = if p.locked { " --locked" } else { "" };
    let mut s = format!(
        r#"# syntax=docker/dockerfile:1

ARG RUST_VERSION={rust}
"#,
        rust = p.rust_version
    );
    if p.css {
        s.push_str(&format!(
            r#"
FROM debian:bookworm-slim AS css
ARG TAILWIND_VERSION={TAILWIND_VERSION}
ARG TARGETARCH
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl \
 && rm -rf /var/lib/apt/lists/*
RUN arch=$([ "$TARGETARCH" = "arm64" ] && echo arm64 || echo x64) \
 && curl -fsSL -o /usr/local/bin/tailwindcss \
    "https://github.com/tailwindlabs/tailwindcss/releases/download/${{TAILWIND_VERSION}}/tailwindcss-linux-$arch" \
 && chmod +x /usr/local/bin/tailwindcss
WORKDIR /app
COPY . .
RUN tailwindcss -i style/app.css -o public/app.css --minify
"#
        ));
    }
    s.push_str(
        r#"
FROM rust:${RUST_VERSION}-slim-bookworm AS build
WORKDIR /app
"#,
    );
    for (key, value) in p.profile {
        s.push_str(&format!("ENV {key}={value}\n"));
    }
    if p.react {
        s.push_str(&format!("COPY --from=node:{NODE_VERSION}-bookworm-slim /usr/local/ /usr/local/\n"));
    }
    if p.scripts || p.react {
        let target = if p.scripts { "rustup target add wasm32-unknown-unknown \\\n && " } else { "" };
        s.push_str(&format!("RUN {target}cargo install chyabrung-cli --version {} --locked\n", env!("CARGO_PKG_VERSION")));
    }
    if p.react {
        s.push_str("COPY package.json package-lock.json ./\nRUN npm ci\n");
    }
    s.push_str("COPY . .\n");
    if p.css {
        s.push_str("COPY --from=css /app/public/app.css public/app.css\n");
    }
    s.push_str(&format!(
        r#"RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/app/target \
    set -eu; \
    cargo build --release{locked}; \
    mkdir -p /out/storage; \
    cp target/release/{app} /out/{app}; \
    for p in public migrations templates views lang chyabrung.toml; do \
      if [ -e "$p" ]; then cp -r "$p" /out/; fi; \
    done"#,
        app = p.app
    ));
    if p.scripts || p.react {
        s.push_str("; \\\n    chy build --scripts; \\\n    mkdir -p /out/dist; \\\n    for d in rust react compressed; do if [ -d dist/$d ]; then cp -r dist/$d /out/dist/$d; fi; done");
    }
    s.push_str(&format!(
        r#"
FROM gcr.io/distroless/cc-debian12:nonroot
WORKDIR /app
COPY --from=busybox:1.37-musl /bin/wget /usr/bin/wget
COPY --from=build --chown=65532:65532 /out /app
ENV APP_ENV=production \
    APP_HOST=0.0.0.0 \
    APP_PORT={PORT} \
    RUST_LOG=info
EXPOSE {PORT}
USER 65532:65532
HEALTHCHECK --interval=10s --timeout=5s --start-period=30s --start-interval=1s --retries=3 \
    CMD ["/usr/bin/wget", "-q", "-O", "/dev/null", "http://127.0.0.1:{PORT}{health}"]
ENTRYPOINT ["/app/{app}"]
"#,
        app = p.app,
        health = chyabrung_core::health::HEALTH_PATH
    ));
    s
}

/// Files kept out of the build context.
pub fn dockerignore() -> &'static str {
    "/target\n/dist\n/deploy\n/storage\n/bin\n/node_modules\n.git\n.env\n.env.*\n!.env.example\n*.db\n*.db-*\n*.sqlite\n*.sqlite-*\nDockerfile\ndocker-compose.yml\n"
}

/// Name of the image, and of the app on every platform (lower case only).
pub fn image_name(app: &str) -> String {
    app.to_ascii_lowercase()
}

/// `docker-compose.yml`: the app and the services it uses. `chy deploy` picks
/// the image with `APP_IMAGE`.
pub fn compose(p: &Plan) -> String {
    let db = p.app.replace('-', "_");
    let mut services = format!(
        r#"services:
  app:
    image: ${{APP_IMAGE:-{image}:latest}}
    build: .
    ports:
      - "${{PORT:-{PORT}}}:{PORT}"
    env_file:
      - path: .env.production
        required: false
    environment:
      APP_ENV: production
      APP_HOST: 0.0.0.0
      APP_PORT: "{PORT}"
"#,
        image = image_name(&p.app)
    );
    let mut volumes = "volumes:\n  storage:\n".to_string();
    match p.database {
        Database::Postgres => services.push_str(&format!(
            "      DATABASE_URL: ${{DATABASE_URL:-postgres://chyabrung:${{POSTGRES_PASSWORD:-chyabrung}}@db:5432/{db}}}\n"
        )),
        Database::Sqlite => services.push_str("      DATABASE_URL: ${DATABASE_URL:-sqlite:///app/storage/database.sqlite}\n"),
        Database::External => services.push_str("      DATABASE_URL: ${DATABASE_URL:?set DATABASE_URL in .env.production}\n"),
        Database::None => {}
    }
    if p.redis {
        services.push_str("      REDIS_URL: ${REDIS_URL:-redis://redis:6379}\n      CACHE_STORE: redis\n");
    }
    services.push_str("    volumes:\n      - storage:/app/storage\n");
    let postgres = p.database == Database::Postgres;
    if postgres || p.redis {
        services.push_str("    depends_on:\n");
        for (name, _) in [("db", postgres), ("redis", p.redis)].iter().filter(|(_, on)| *on) {
            services.push_str(&format!("      {name}:\n        condition: service_healthy\n"));
        }
    }
    services.push_str("    stop_grace_period: 35s\n    restart: unless-stopped\n");
    if postgres {
        services.push_str(&format!(
            r#"
  db:
    image: postgres:17-alpine
    environment:
      POSTGRES_USER: chyabrung
      POSTGRES_PASSWORD: ${{POSTGRES_PASSWORD:-chyabrung}}
      POSTGRES_DB: {db}
    volumes:
      - pgdata:/var/lib/postgresql/data
    healthcheck:
      test: ["CMD-SHELL", "pg_isready -U chyabrung -d {db}"]
      interval: 5s
      timeout: 3s
      retries: 10
    restart: unless-stopped
"#
        ));
        volumes.push_str("  pgdata:\n");
    }
    if p.redis {
        services.push_str(
            r#"
  redis:
    image: redis:7-alpine
    command: ["redis-server", "--appendonly", "yes"]
    volumes:
      - redisdata:/data
    healthcheck:
      test: ["CMD", "redis-cli", "ping"]
      interval: 5s
      timeout: 3s
      retries: 10
    restart: unless-stopped
"#,
        );
        volumes.push_str("  redisdata:\n");
    }
    format!("{services}\n{volumes}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(css: bool, scripts: bool) -> Plan {
        Plan {
            app: "my-app".into(),
            rust_version: "1.99".into(),
            css,
            scripts,
            react: false,
            locked: true,
            database: Database::Postgres,
            redis: true,
            profile: crate::util::release_profile(""),
        }
    }

    #[test]
    fn plain_dockerfile() {
        let d = dockerfile(&plan(false, false));
        assert!(d.contains("ARG RUST_VERSION=1.99"));
        assert!(d.contains("cargo build --release --locked;"));
        assert!(d.contains("cp target/release/my-app /out/my-app"));
        assert!(d.contains("ENTRYPOINT [\"/app/my-app\"]"));
        assert!(d.contains("APP_HOST=0.0.0.0"));
        assert!(d.contains("ENV CARGO_PROFILE_RELEASE_LTO=thin"));
        assert!(d.contains("http://127.0.0.1:8000/_chy/health"));
        assert!(!d.contains("tailwind"));
        assert!(!d.contains("wasm"));
        assert!(!d.contains("{{"), "unescaped braces");
    }

    #[test]
    fn css_and_scripts_dockerfile() {
        let d = dockerfile(&plan(true, true));
        assert!(d.contains("FROM debian:bookworm-slim AS css"));
        assert!(d.contains("releases/download/${TAILWIND_VERSION}/tailwindcss-linux-$arch"));
        assert!(d.contains("COPY --from=css /app/public/app.css public/app.css"));
        assert!(d.contains("cargo install chyabrung-cli --version"));
        assert!(d.contains("chy build --scripts"));
        assert!(d.contains("cp -r dist/$d /out/dist/$d") && !d.contains("npm ci"));
        let d = dockerfile(&Plan { react: true, ..plan(false, false) });
        assert!(d.contains("RUN npm ci\nCOPY . .") && d.contains("chy build --scripts") && !d.contains("wasm32"));
    }

    #[test]
    fn compose_file() {
        let c = compose(&plan(false, false));
        assert!(c.contains("DATABASE_URL: ${DATABASE_URL:-postgres://chyabrung:${POSTGRES_PASSWORD:-chyabrung}@db:5432/my_app}"));
        assert!(c.contains("REDIS_URL: ${REDIS_URL:-redis://redis:6379}"));
        assert!(c.contains("condition: service_healthy"));
        assert!(c.contains("image: ${APP_IMAGE:-my-app:latest}"));
        assert!(c.contains("stop_grace_period: 35s"));
        assert!(c.ends_with("volumes:\n  storage:\n  pgdata:\n  redisdata:\n"), "{c}");
    }

    #[test]
    fn compose_has_only_what_the_app_uses() {
        let c = compose(&Plan { database: Database::Sqlite, redis: false, ..plan(false, false) });
        assert!(c.contains("sqlite:///app/storage/database.sqlite"));
        assert!(!c.contains("postgres") && !c.contains("redis") && !c.contains("depends_on"), "{c}");
        let c = compose(&Plan { database: Database::None, redis: false, ..plan(false, false) });
        assert!(!c.contains("DATABASE_URL"));
    }

    #[test]
    fn versions() {
        assert_eq!(parse_rust_version("rustc 1.99.0 (b940084d7 2026-09-28)").as_deref(), Some("1.99"));
        assert_eq!(parse_rust_version("rustc 1.100.0-nightly (abc 2026-11-01)"), None);
    }

    #[test]
    fn apps_must_build_on_their_own() {
        assert!(check_standalone("[dependencies]\nchyabrung = { version = \"0.2\" }\nmine = { path = \"crates/mine\" }").is_ok());
        assert!(check_standalone("[dependencies]\nchyabrung = { path = \"../framework\" }").unwrap_err().contains("chyabrung"));
        assert!(check_standalone("[dependencies]\nserde.workspace = true\nx = { workspace = true }").is_err());
    }
}
