//! `--target docker`: build the image and run it here with Docker Compose,
//! or push it to a registry.

use super::shell::{Cmd, Shell};
use super::{previous, sorted_releases, Ctx};
use crate::util::{ok, step, CliResult};
use super::config::Target;

/// A `docker compose` command that uses `release`.
fn compose(ctx: &Ctx, release: &str) -> CliResult<Cmd> {
    let mut cmd = Cmd::new("docker")
        .args(["compose", "--env-file", &ctx.cfg.env_file])
        .env("APP_IMAGE", format!("{}:{release}", ctx.name));
    // DB_HOST and friends: the compose file only knows DATABASE_URL.
    if ctx.env.get("DATABASE_URL").is_none() && !ctx.env.uses_compose_database(&ctx.features) {
        cmd = cmd.env("DATABASE_URL", ctx.env.database_url()?);
    }
    Ok(cmd)
}

/// The release that is running, if any.
fn live(ctx: &Ctx) -> CliResult<Option<String>> {
    let id = ctx.sh.read(&compose(ctx, "latest")?.args(["ps", "-q", "app"]), "4f5e6d")?;
    let Some(id) = id.lines().next().filter(|l| !l.is_empty()) else { return Ok(None) };
    let image = ctx.sh.read(&Cmd::new("docker").args(["inspect", "--format", "{{.Config.Image}}", id]), &format!("{}:20260102000000", ctx.name))?;
    Ok(sorted_releases(image.rsplit(':').next()).pop())
}

fn start(ctx: &Ctx, release: &str) -> CliResult {
    let timeout = super::HEALTH_TIMEOUT.to_string();
    ctx.sh.run(&compose(ctx, release)?.args(["up", "-d", "--no-build", "--remove-orphans", "--wait", "--wait-timeout", &timeout]))
}

fn migrate(ctx: &Ctx, release: &str, command: &str) -> CliResult {
    ctx.sh.run(&compose(ctx, release)?.args(["run", "--rm", "-e", &format!("CHY_MIGRATE={command}"), "app"]))
}

fn image_rm(sh: &Shell, image: &str) {
    let _ = sh.read(&Cmd::new("docker").args(["image", "rm", image]), "");
}

fn tag(ctx: &Ctx, release: &str, to: &str) -> CliResult {
    ctx.sh.run(&Cmd::new("docker").args(["tag", &format!("{}:{release}", ctx.name), to]))
}

fn check_compose_file() -> CliResult {
    match std::fs::read_to_string("docker-compose.yml") {
        Ok(s) if !s.contains("APP_IMAGE") => {
            Err("the `app` service in docker-compose.yml needs `image: ${APP_IMAGE}`, so a deploy can choose the release (or run `chy docker --force`)".into())
        }
        _ => Ok(()),
    }
}

pub fn deploy(ctx: &mut Ctx, release: &str) -> CliResult {
    if let Some(registry) = ctx.cfg.docker.registry.clone() {
        return push(ctx, release, &registry);
    }
    check_compose_file()?;
    ctx.load_env(Target::Docker)?;
    ctx.check_env(Target::Docker)?;
    ctx.build_image(release, None)?;
    let before = live(ctx)?;
    let image = format!("{}:{release}", ctx.name);
    if ctx.migrations {
        step("running migrations");
        migrate(ctx, release, "run").inspect_err(|_| image_rm(&ctx.sh, &image))?;
    }
    step("starting the new version");
    if let Err(e) = start(ctx, release) {
        let _ = ctx.sh.run(&compose(ctx, release)?.args(["logs", "--tail", "40", "app"]));
        let Some(before) = before else { return Err(e) };
        step(&format!("not healthy; going back to {before}"));
        start(ctx, &before)?;
        image_rm(&ctx.sh, &image);
        return Err(format!("{e}\n  {before} is live again"));
    }
    tag(ctx, release, &format!("{}:latest", ctx.name))?;
    ctx.prune_images(release);
    done(ctx, &format!("deployed {release} → http://localhost:{}", ctx.env.get("PORT").unwrap_or_else(|| "8000".into())))
}

fn push(ctx: &Ctx, release: &str, registry: &str) -> CliResult {
    ctx.build_image(release, Some("linux/amd64"))?;
    step(&format!("pushing to {registry}"));
    for t in [release, "latest"] {
        let image = format!("{registry}:{t}");
        tag(ctx, release, &image)?;
        ctx.sh.run(&Cmd::new("docker").args(["push", &image]))?;
    }
    ctx.prune_images(release);
    done(ctx, &format!("pushed {registry}:{release}"))
}

/// The closing line; a dry run has done nothing.
pub fn done(ctx: &Ctx, message: &str) -> CliResult {
    ok(if ctx.sh.dry { "dry run finished; nothing was changed" } else { message });
    Ok(())
}

fn local_only(ctx: &Ctx) -> CliResult {
    match &ctx.cfg.docker.registry {
        Some(r) => Err(format!("`chy` only pushes to {r}; start an older tag where the image runs")),
        None => Ok(()),
    }
}

pub fn rollback(ctx: &mut Ctx, to: Option<&str>, migrations: u32) -> CliResult {
    local_only(ctx)?;
    ctx.load_env(Target::Docker)?;
    let live = live(ctx)?.ok_or("nothing is deployed yet")?;
    let to = previous(&ctx.local_images()?, &live, to)?;
    if migrations > 0 {
        step("undoing migrations");
        migrate(ctx, &live, &format!("rollback:{migrations}"))?;
    }
    start(ctx, &to)?;
    tag(ctx, &to, &format!("{}:latest", ctx.name))?;
    image_rm(&ctx.sh, &format!("{}:{live}", ctx.name));
    done(ctx, &format!("{to} is live; {live} was removed"))
}

pub fn releases(ctx: &mut Ctx) -> CliResult<(Vec<String>, Option<String>)> {
    local_only(ctx)?;
    if !std::path::Path::new(&ctx.cfg.env_file).exists() {
        return Ok((Vec::new(), None));
    }
    ctx.load_env(Target::Docker)?;
    Ok((ctx.local_images()?, live(ctx)?))
}

#[cfg(test)]
mod tests {
    use super::super::tests::ctx;
    use super::*;

    #[test]
    fn rollback_undoes_migrations_with_the_newer_version() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), "APP_ENV=production\n").unwrap();
        let mut c = ctx("", "");
        c.cfg.env_file = file.path().to_string_lossy().into_owned();
        rollback(&mut c, None, 2).unwrap();
        let s = c.sh.shown();
        let undo = s.find("CHY_MIGRATE=rollback:2").unwrap();
        let start = s.find("up -d --no-build").unwrap();
        assert!(undo < start, "{s}");
        assert!(s.contains("docker tag shop:20260101000000 shop:latest") && s.contains("image rm shop:20260102000000"), "{s}");
    }

    #[test]
    fn registry_only_pushes() {
        let c = ctx("[deploy.docker]\nregistry = \"ghcr.io/me/shop\"", "");
        assert!(local_only(&c).is_err());
    }
}
