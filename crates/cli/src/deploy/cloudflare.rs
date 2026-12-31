//! `--target cloudflare`: Cloudflare Containers behind a Worker.
//!
//! `deploy/cloudflare/wrangler.json` lists the image of every kept release,
//! and its `APP_RELEASE` picks the live one, so a rollback is a small change
//! of settings. Commit the folder.

use super::config::Target;
use super::shell::{Cmd, SecretFile};
use super::{docker::done, outdated, previous, sorted_releases, Ctx};
use crate::util::{ok, step, CliResult};
use serde_json::{json, Value};

const CONFIG: &str = "deploy/cloudflare/wrangler.json";
const WORKER: &str = "deploy/cloudflare/worker.js";
const WORKER_SOURCE: &str = include_str!("../../assets/deploy/worker.js");

fn wrangler(args: &[&str]) -> Cmd {
    Cmd::new("npx").args(["--yes", "wrangler@4"]).args(args.iter().copied())
}

fn read_config() -> CliResult<Option<Value>> {
    match std::fs::read_to_string(CONFIG) {
        Ok(s) => serde_json::from_str(&s).map(Some).map_err(|e| format!("{CONFIG}: {e}")),
        Err(_) => Ok(None),
    }
}

fn live(config: &Value) -> Option<String> {
    config["vars"]["APP_RELEASE"].as_str().map(str::to_owned)
}

fn known(config: &Value) -> Vec<String> {
    let images = config["containers"][0]["images"].as_object();
    sorted_releases(images.into_iter().flatten().filter_map(|(k, _)| k.strip_prefix('r')))
}

/// `config` (or a new one) with `[deploy.cloudflare]` applied. Other changes
/// made to the file by hand stay.
fn configured(ctx: &Ctx, config: Option<Value>, account: &str) -> Value {
    let cf = &ctx.cfg.cloudflare;
    let mut c = config.unwrap_or_else(|| {
        json!({
            "main": "worker.js",
            "compatibility_date": jiff::Timestamp::now().strftime("%Y-%m-%d").to_string(),
            "observability": {"enabled": true},
            "containers": [{"class_name": "AppContainer", "scheduling_policy": "durable_object", "images": {}}],
            "durable_objects": {"bindings": [{"name": "APP", "class_name": "AppContainer"}]},
            "exports": {"AppContainer": {"type": "durable-object", "storage": "sqlite"}},
        })
    });
    c["name"] = json!(ctx.name.replace('_', "-"));
    c["account_id"] = json!(account);
    c["vars"]["CONTAINER_INSTANCE"] = json!(cf.instance);
    c["vars"]["CONTAINER_COUNT"] = json!(cf.instances.max(1).to_string());
    c["vars"]["CONTAINER_SLEEP_AFTER"] = json!(cf.sleep_after.clamp(1, 360).to_string());
    c["vars"]["TRUST_PROXY"] = json!("x-real-ip");
    if let Some(d) = &cf.domain {
        c["routes"] = json!([{"pattern": d, "custom_domain": true}]);
    }
    c
}

/// Make `release` live, and forget releases that are no longer kept.
fn with_release(mut config: Value, release: &str, image: Option<&str>, keep: usize) -> Value {
    config["vars"]["APP_RELEASE"] = json!(release);
    if let Some(image) = image {
        config["containers"][0]["images"][format!("r{release}")] = json!({"image": image});
    }
    let all = known(&config);
    for old in outdated(&all, release, keep) {
        forget(&mut config, old);
    }
    config
}

fn forget(config: &mut Value, release: &str) {
    if let Some(images) = config["containers"][0]["images"].as_object_mut() {
        images.shift_remove(&format!("r{release}"));
    }
}

fn write_config(ctx: &Ctx, config: &Value) -> CliResult {
    let text = serde_json::to_string_pretty(config).map_err(|e| e.to_string())? + "\n";
    if ctx.sh.dry {
        println!("\n# {CONFIG}\n{text}");
        return Ok(());
    }
    std::fs::create_dir_all("deploy/cloudflare").map_err(|e| e.to_string())?;
    std::fs::write(CONFIG, text).map_err(|e| format!("cannot write {CONFIG}: {e}"))
}

fn account(ctx: &Ctx, config: Option<&Value>) -> CliResult<String> {
    let known = ctx.cfg.cloudflare.account_id.clone().or_else(|| std::env::var("CLOUDFLARE_ACCOUNT_ID").ok());
    if let Some(id) = known.or_else(|| config.and_then(|c| c["account_id"].as_str().map(str::to_owned))) {
        return Ok(id);
    }
    let login = "log in first: `npx wrangler login`";
    let out = ctx.sh.read(&wrangler(&["whoami", "--json"]), r#"{"loggedIn":true,"accounts":[{"id":"0123456789abcdef0123456789abcdef"}]}"#).map_err(|_| login)?;
    one_account(&out)?.ok_or_else(|| login.into())
}

fn one_account(whoami: &str) -> CliResult<Option<String>> {
    let v: Value = serde_json::from_str(whoami).map_err(|e| format!("unexpected answer from `wrangler whoami`: {e}"))?;
    match v["accounts"].as_array().map(Vec::as_slice) {
        Some([only]) => Ok(only["id"].as_str().map(str::to_owned)),
        Some([_, _, ..]) => Err("you have several Cloudflare accounts: set `account_id` in [deploy.cloudflare]".into()),
        _ => Ok(None),
    }
}

/// Push the image; returns its reference with the digest.
fn push(ctx: &Ctx, release: &str, account: &str) -> CliResult<String> {
    step("pushing the image to Cloudflare");
    let local = format!("{}:{release}", ctx.name);
    ctx.sh.run(&wrangler(&["containers", "push", &local]).env("CLOUDFLARE_ACCOUNT_ID", account))?;
    let example = format!("[\"registry.cloudflare.com/{account}/{}@sha256:{}\"]", ctx.name, "0".repeat(64));
    let out = ctx.sh.read(&Cmd::new("docker").args(["image", "inspect", &local, "--format", "{{json .RepoDigests}}"]), &example)?;
    let digests: Vec<String> = serde_json::from_str(&out).unwrap_or_default();
    digests
        .into_iter()
        .find(|d| d.starts_with("registry.cloudflare.com/"))
        .ok_or_else(|| "the image was pushed, but Docker does not know its digest".into())
}

/// Deploy the Worker; returns its address.
fn publish(ctx: &Ctx, secrets: Option<&SecretFile>) -> CliResult<Option<String>> {
    let output = SecretFile::new(&ctx.sh, "wrangler.ndjson", "")?;
    let mut cmd = wrangler(&["deploy", "--config", CONFIG]).env("WRANGLER_OUTPUT_FILE_PATH", output.absolute());
    if let Some(s) = secrets {
        cmd = cmd.args(["--secrets-file", &s.absolute()]);
    }
    ctx.sh.run(&cmd)?;
    if let Some(d) = &ctx.cfg.cloudflare.domain {
        return Ok(Some(format!("https://{d}")));
    }
    if ctx.sh.dry {
        return Ok(Some(format!("https://{}.example.workers.dev", ctx.name)));
    }
    Ok(address(&std::fs::read_to_string(output.path()).unwrap_or_default()))
}

/// The first address in Wrangler's output file.
fn address(output: &str) -> Option<String> {
    let deploy = output.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).find(|v| v["type"] == "deploy")?;
    let target = deploy["targets"].as_array()?.iter().filter_map(|t| t.as_str()).find(|t| t.contains('.'))?;
    let target = target.split_whitespace().next()?;
    Some(if target.contains("://") { target.into() } else { format!("https://{target}") })
}

/// Run migrations from here: the database is reachable from the internet,
/// since Cloudflare's containers have to reach it too.
fn migrate(ctx: &Ctx, image: &str, command: &str) -> CliResult {
    let mut settings = String::new();
    for (k, v) in ctx.env.for_platform() {
        if v.contains('\n') {
            return Err(format!("{k} has several lines, which containers can't take from a file"));
        }
        settings.push_str(&format!("{k}={v}\n"));
    }
    let file = SecretFile::new(&ctx.sh, "migrate.env", &settings)?;
    let command = format!("CHY_MIGRATE={command}");
    ctx.sh.run(&Cmd::new("docker").args(["run", "--rm", "--platform", "linux/amd64", "--env-file", &file.path(), "-e", &command, image]))
}

fn needs(ctx: &Ctx) -> CliResult {
    ctx.sh.needs("npx", "install Node.js from https://nodejs.org")?;
    ctx.sh.needs("curl", "https://curl.se")
}

pub fn deploy(ctx: &mut Ctx, release: &str) -> CliResult {
    needs(ctx)?;
    ctx.load_env(Target::Cloudflare)?;
    ctx.check_env(Target::Cloudflare)?;
    let before = read_config()?;
    let account = account(ctx, before.as_ref())?;
    ctx.build_image(release, Some("linux/amd64"))?;
    let image = push(ctx, release, &account)?;
    if ctx.migrations {
        step("running migrations");
        migrate(ctx, &format!("{}:{release}", ctx.name), "run")?;
    }
    step("deploying the Worker");
    if !ctx.sh.dry && !std::path::Path::new(WORKER).exists() {
        std::fs::create_dir_all("deploy/cloudflare").map_err(|e| e.to_string())?;
        std::fs::write(WORKER, WORKER_SOURCE.replace("\r\n", "\n")).map_err(|e| format!("cannot write {WORKER}: {e}"))?;
        ok(&format!("wrote {WORKER}"));
    }
    let config = with_release(configured(ctx, before.clone(), &account), release, Some(&image), ctx.cfg.keep);
    write_config(ctx, &config)?;
    let settings: serde_json::Map<String, Value> = ctx.env.for_platform().into_iter().map(|(k, v)| (k, v.into())).collect();
    let secrets = SecretFile::new(&ctx.sh, "secrets.json", &Value::Object(settings).to_string())?;
    let result = publish(ctx, Some(&secrets)).and_then(|url| match &url {
        Some(u) => {
            step("waiting for the new version");
            ctx.wait_until_live(u, release).map(|_| url)
        }
        None => Ok(None),
    });
    match result {
        Ok(url) => {
            ctx.prune_images(release);
            done(ctx, &format!("deployed {release} → {}", url.unwrap_or_else(|| "see the address above".into())))
        }
        Err(e) => {
            let Some((before, old)) = before.and_then(|b| live(&b).map(|l| (b, l))) else {
                if !ctx.sh.dry {
                    let _ = std::fs::remove_file(CONFIG); // nothing was live before
                }
                return Err(e);
            };
            step(&format!("going back to {old}"));
            write_config(ctx, &before)?;
            publish(ctx, None)?;
            Err(format!("{e}\n  {old} is live again"))
        }
    }
}

pub fn rollback(ctx: &mut Ctx, to: Option<&str>, migrations: u32) -> CliResult {
    needs(ctx)?;
    let config = read_config()?.ok_or("nothing is deployed yet")?;
    let live = live(&config).ok_or("nothing is deployed yet")?;
    let to = previous(&known(&config), &live, to)?;
    if migrations > 0 {
        ctx.load_env(Target::Cloudflare)?;
        step("undoing migrations");
        let local = ctx.local_images()?.contains(&live);
        if !local && !ctx.sh.dry {
            return Err(format!("undoing migrations needs the image {}:{live}, which is on the computer that deployed it", ctx.name));
        }
        migrate(ctx, &format!("{}:{live}", ctx.name), &format!("rollback:{migrations}"))?;
    }
    let mut new = with_release(config, &to, None, usize::MAX);
    forget(&mut new, &live);
    write_config(ctx, &new)?;
    if let Some(url) = publish(ctx, None)? {
        ctx.wait_until_live(&url, &to)?;
    }
    done(ctx, &format!("{to} is live; {live} was removed"))
}

pub fn releases(_: &Ctx) -> CliResult<(Vec<String>, Option<String>)> {
    Ok(read_config()?.map(|c| (known(&c), live(&c))).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::super::tests::ctx;
    use super::*;

    #[test]
    fn config_is_the_release_history() {
        let c = ctx("[deploy.cloudflare]\ndomain = \"shop.example.com\"", "");
        let mut config = configured(&c, None, "acc");
        for r in ["20260101000000", "20260102000000", "20260103000000"] {
            config = with_release(config, r, Some("img"), 2);
        }
        assert_eq!(known(&config), ["20260102000000", "20260103000000"]);
        assert_eq!(live(&config).as_deref(), Some("20260103000000"));
        assert_eq!(config["routes"][0]["pattern"], "shop.example.com");
        assert_eq!(config["vars"]["TRUST_PROXY"], "x-real-ip");
        config["observability"]["enabled"] = json!(false);
        let again = configured(&c, Some(config.clone()), "acc");
        assert_eq!(again, config, "edits by hand stay");
        let back = with_release(config, "20260102000000", None, usize::MAX);
        assert_eq!(live(&back).as_deref(), Some("20260102000000"));
    }

    #[test]
    fn reads_wrangler_answers() {
        assert_eq!(one_account(r#"{"accounts":[{"id":"a"}]}"#).unwrap().as_deref(), Some("a"));
        assert_eq!(one_account(r#"{"loggedIn":false}"#).unwrap(), None);
        assert!(one_account(r#"{"accounts":[{"id":"a"},{"id":"b"}]}"#).is_err());
        let out = "{\"type\":\"wrangler-session\"}\n{\"type\":\"deploy\",\"targets\":[\"https://shop.me.workers.dev\"]}\n";
        assert_eq!(address(out).as_deref(), Some("https://shop.me.workers.dev"));
        assert_eq!(address(""), None);
    }
}
