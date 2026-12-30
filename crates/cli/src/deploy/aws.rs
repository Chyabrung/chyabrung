//! `--target aws`: Amazon ECS Express Mode. The image goes to ECR, the
//! settings to SSM Parameter Store (encrypted), and ECS runs the app behind
//! a load balancer with HTTPS and auto scaling.

use super::config::Target;
use super::shell::{Cmd, SecretFile};
use super::{docker::done, outdated, previous, sorted_releases, Ctx};
use crate::util::{step, CliResult};
use serde_json::{json, Value};

/// Shared by all Express Mode services of an account.
const INFRASTRUCTURE_ROLE: &str = "ecsInfrastructureRoleForExpressServices";
const PORT: u16 = 8000;

struct Aws<'a> {
    ctx: &'a Ctx,
    region: String,
    account: String,
    /// `aws`, or e.g. `aws-cn`.
    partition: String,
}

fn parse(text: &str) -> CliResult<Value> {
    if text.is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(text).map_err(|e| format!("unexpected answer from `aws`: {e}"))
}

impl<'a> Aws<'a> {
    fn new(ctx: &'a Ctx) -> CliResult<Self> {
        ctx.sh.needs("aws", "https://aws.amazon.com/cli/")?;
        let region = match &ctx.cfg.aws.region {
            Some(r) => r.clone(),
            None => ctx
                .sh
                .read(&Cmd::new("aws").args(["configure", "get", "region"]), "us-east-1")
                .ok()
                .or_else(|| std::env::var("AWS_REGION").ok())
                .filter(|r| !r.is_empty())
                .ok_or("which region? Add it to chyabrung.toml:\n\n[deploy.aws]\nregion = \"us-east-1\"")?,
        };
        let mut aws = Self { ctx, region, account: String::new(), partition: "aws".into() };
        let me = aws
            .read(&["sts", "get-caller-identity"], json!({"Account": "123456789012", "Arn": "arn:aws:iam::123456789012:user/you"}))
            .map_err(|e| format!("{e}\n  log in first: `aws configure` or `aws login`"))?;
        aws.account = text(&me["Account"])?;
        aws.partition = me["Arn"].as_str().and_then(|a| a.split(':').nth(1)).unwrap_or("aws").to_string();
        Ok(aws)
    }

    fn cmd(&self, args: &[&str]) -> Cmd {
        Cmd::new("aws").args(args.iter().copied()).args(["--region", &self.region, "--output", "json"]).env("AWS_PAGER", "")
    }

    fn read(&self, args: &[&str], example: Value) -> CliResult<Value> {
        parse(&self.ctx.sh.read(&self.cmd(args), &example.to_string())?)
    }

    fn call(&self, args: &[&str]) -> CliResult {
        self.read(args, Value::Null).map(|_| ())
    }

    /// Like `read`, with `None` when the thing does not exist.
    fn find(&self, args: &[&str], example: Value) -> CliResult<Option<Value>> {
        match self.read(args, example) {
            Ok(v) => Ok(Some(v)),
            Err(e) if ["NotFound", "NoSuchEntity"].iter().any(|m| e.contains(m)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn arn(&self, service: &str, resource: &str) -> String {
        format!("arn:{}:{service}:{}:{}:{resource}", self.partition, self.region, self.account)
    }

    fn registry(&self) -> String {
        let suffix = if self.partition == "aws-cn" { ".cn" } else { "" };
        format!("{}.dkr.ecr.{}.amazonaws.com{suffix}", self.account, self.region)
    }

    fn image(&self, release: &str) -> String {
        format!("{}/{}:{release}", self.registry(), self.ctx.name)
    }

    fn service_arn(&self) -> String {
        self.arn("ecs", &format!("service/default/{}", self.ctx.name))
    }

    fn parameters(&self) -> String {
        format!("/chyabrung/{}/", self.ctx.name)
    }

    /// The running service, or `None` before the first deploy.
    fn service(&self) -> CliResult<Option<Value>> {
        let example = json!({"service": {
            "status": {"statusCode": "ACTIVE"},
            "activeConfigurations": [{
                "createdAt": "2026-01-02",
                "executionRoleArn": "arn:aws:iam::123456789012:role/shop-ecs-execution",
                "primaryContainer": {"image": self.image("20260102000000"), "containerPort": PORT},
                "networkConfiguration": {"subnets": ["subnet-1"], "securityGroups": ["sg-1"]},
                "ingressPaths": [{"accessType": "PUBLIC", "endpoint": "shop.ecs.us-east-1.on.aws"}],
            }],
        }});
        let found = self.find(&["ecs", "describe-express-gateway-service", "--service-arn", &self.service_arn()], example)?;
        Ok(found.map(|v| v["service"].clone()).filter(|s| s["status"]["statusCode"] == "ACTIVE"))
    }

    fn push(&self, release: &str) -> CliResult {
        step("pushing the image to ECR");
        let sh = &self.ctx.sh;
        let name = self.ctx.name.as_str();
        if self.find(&["ecr", "describe-repositories", "--repository-names", name], Value::Null)?.is_none() {
            self.call(&["ecr", "create-repository", "--repository-name", name, "--image-scanning-configuration", "scanOnPush=true"])?;
        }
        let password = sh.read(&Cmd::new("aws").args(["ecr", "get-login-password", "--region", &self.region]), "")?;
        sh.read(&Cmd::new("docker").args(["login", "--username", "AWS", "--password-stdin", &self.registry()]).stdin(password), "")?;
        let image = self.image(release);
        sh.run(&Cmd::new("docker").args(["tag", &format!("{name}:{release}"), &image]))?;
        sh.run(&Cmd::new("docker").args(["push", &image]))
    }

    /// Store the settings encrypted; returns ECS `secrets` entries.
    fn store_settings(&self) -> CliResult<Value> {
        step("storing the settings in SSM Parameter Store");
        let mut out = Vec::new();
        for (key, value) in self.ctx.env.for_platform() {
            let name = format!("{}{key}", self.parameters());
            let input = json!({"Name": name, "Value": value, "Type": "SecureString", "Overwrite": true});
            // In a file, since other users can see the arguments of a program.
            let file = SecretFile::new(&self.ctx.sh, "parameter.json", &input.to_string())?;
            self.call(&["ssm", "put-parameter", "--cli-input-json", &format!("file://{}", file.path())]).map_err(|e| format!("{key}: {e}"))?;
            out.push(json!({"name": key, "valueFrom": self.arn("ssm", &format!("parameter{name}"))}));
        }
        Ok(Value::Array(out))
    }

    /// Create a role if it is missing. Returns its ARN and whether it is new.
    fn role(&self, name: &str, principal: &str, policy: &str) -> CliResult<(String, bool)> {
        let example = json!({"Role": {"Arn": format!("arn:aws:iam::123456789012:role/{name}")}});
        if let Some(r) = self.find(&["iam", "get-role", "--role-name", name], example.clone())? {
            return Ok((text(&r["Role"]["Arn"])?, false));
        }
        let trust = json!({"Version": "2012-10-17", "Statement": [{"Effect": "Allow", "Principal": {"Service": principal}, "Action": "sts:AssumeRole"}]});
        let r = self.read(&["iam", "create-role", "--role-name", name, "--assume-role-policy-document", &trust.to_string()], example)?;
        let policy = format!("arn:{}:iam::aws:policy/service-role/{policy}", self.partition);
        self.call(&["iam", "attach-role-policy", "--role-name", name, "--policy-arn", &policy])?;
        Ok((text(&r["Role"]["Arn"])?, true))
    }

    /// The execution role (starts the app, reads its settings) and the
    /// infrastructure role (manages the load balancer).
    fn roles(&self) -> CliResult<(String, String)> {
        let name = format!("{}-ecs-execution", self.ctx.name);
        let (execution, new) = self.role(&name, "ecs-tasks.amazonaws.com", "AmazonECSTaskExecutionRolePolicy")?;
        let read = json!({"Version": "2012-10-17", "Statement": [{
            "Effect": "Allow",
            "Action": ["ssm:GetParameters"],
            "Resource": self.arn("ssm", &format!("parameter{}*", self.parameters())),
        }]});
        self.call(&["iam", "put-role-policy", "--role-name", &name, "--policy-name", "settings", "--policy-document", &read.to_string()])?;
        let (infrastructure, new2) = self.role(INFRASTRUCTURE_ROLE, "ecs.amazonaws.com", "AmazonECSInfrastructureRoleforExpressGatewayServices")?;
        if new || new2 {
            println!("  waiting for the new roles to work");
            self.ctx.sh.sleep(15);
        }
        Ok((execution, infrastructure))
    }

    fn log_group(&self) -> String {
        format!("/chyabrung/{}", self.ctx.name)
    }

    fn create_log_group(&self) -> CliResult {
        match self.call(&["logs", "create-log-group", "--log-group-name", &self.log_group()]) {
            Err(e) if !e.contains("ResourceAlreadyExists") => Err(e),
            _ => Ok(()),
        }
    }

    /// Run the image once with `CHY_MIGRATE` and wait for it to end. It uses
    /// the network of the service, so it reaches the same database.
    fn migrate(&self, container: &Value, execution_role: &str, service: Option<&Value>, command: &str) -> CliResult {
        let aws = &self.ctx.cfg.aws;
        let family = format!("{}-migrate", self.ctx.name);
        let mut environment = container["environment"].as_array().cloned().unwrap_or_default();
        environment.push(json!({"name": "CHY_MIGRATE", "value": command}));
        let mut definition = json!({
            "family": family,
            "requiresCompatibilities": ["FARGATE"],
            "networkMode": "awsvpc",
            "cpu": aws.cpu,
            "memory": aws.memory,
            "executionRoleArn": execution_role,
            "containerDefinitions": [{
                "name": "migrate",
                "image": container["image"],
                "essential": true,
                "environment": environment,
                "secrets": container["secrets"].as_array().cloned().unwrap_or_default(),
                "logConfiguration": {"logDriver": "awslogs", "options": {
                    "awslogs-group": self.log_group(), "awslogs-region": self.region, "awslogs-stream-prefix": "migrate",
                }},
            }],
        });
        if let Some(role) = &aws.task_role {
            definition["taskRoleArn"] = json!(role);
        }
        let task = self.read(
            &["ecs", "register-task-definition", "--cli-input-json", &definition.to_string()],
            json!({"taskDefinition": {"taskDefinitionArn": "arn:aws:ecs:us-east-1:123456789012:task-definition/shop-migrate:1"}}),
        )?;
        let running = service.map(|s| &newest(s)["networkConfiguration"]);
        let mut subnets = json!(aws.subnets);
        let mut groups = json!(aws.security_groups);
        if let Some(net) = running.filter(|_| aws.subnets.is_empty()) {
            subnets = net["subnets"].clone();
            groups = net["securityGroups"].clone();
        }
        if subnets.as_array().is_none_or_empty() {
            subnets = self.read(
                &["ec2", "describe-subnets", "--filters", "Name=default-for-az,Values=true", "--query", "Subnets[].SubnetId"],
                json!(["subnet-1"]),
            )?;
        }
        if subnets.as_array().is_none_or_empty() {
            return Err("this region has no default network: set `subnets` and `security_groups` in [deploy.aws]".into());
        }
        let mut network = json!({"subnets": subnets, "assignPublicIp": "ENABLED"});
        if !groups.as_array().is_none_or_empty() {
            network["securityGroups"] = groups;
        }
        let input = json!({
            "cluster": "default",
            "launchType": "FARGATE",
            "taskDefinition": task["taskDefinition"]["taskDefinitionArn"],
            "networkConfiguration": {"awsvpcConfiguration": network},
        });
        let run = self.read(
            &["ecs", "run-task", "--cli-input-json", &input.to_string()],
            json!({"tasks": [{"taskArn": "arn:aws:ecs:us-east-1:123456789012:task/default/1"}]}),
        )?;
        let arn = run["tasks"][0]["taskArn"].as_str().ok_or_else(|| format!("the migration did not start: {}", run["failures"]))?.to_string();
        self.call(&["ecs", "wait", "tasks-stopped", "--cluster", "default", "--tasks", &arn])?;
        let ended = self.read(
            &["ecs", "describe-tasks", "--cluster", "default", "--tasks", &arn],
            json!({"tasks": [{"containers": [{"exitCode": 0}]}]}),
        )?;
        let task = &ended["tasks"][0];
        if task["containers"][0]["exitCode"] == 0 {
            return Ok(());
        }
        self.show_logs();
        Err(format!("the migrations failed: {}", task["stoppedReason"].as_str().unwrap_or("see the log above")))
    }

    fn show_logs(&self) {
        let _ = self.ctx.sh.run(&Cmd::new("aws").args(["logs", "tail", &self.log_group(), "--since", "15m", "--region", &self.region]).env("AWS_PAGER", ""));
    }

    /// ARN and status of the newest deployment of the service.
    fn deployment(&self, example: &str) -> CliResult<Option<(String, String)>> {
        let v = self.read(
            &["ecs", "list-service-deployments", "--cluster", "default", "--service", &self.ctx.name],
            json!({"serviceDeployments": [{"serviceDeploymentArn": example, "status": "SUCCESSFUL", "createdAt": "2026-01-01"}]}),
        )?;
        Ok(latest_deployment(&v))
    }

    /// Wait for a deployment other than `before` to finish.
    fn wait(&self, before: Option<&str>) -> CliResult {
        step("waiting for the new version to take over (this takes some minutes)");
        for _ in 0..180 {
            match self.deployment("new")? {
                Some((arn, status)) if Some(arn.as_str()) != before => match status.as_str() {
                    "SUCCESSFUL" => return Ok(()),
                    "PENDING" | "IN_PROGRESS" => {}
                    // ECS is still moving visitors back.
                    "ROLLBACK_REQUESTED" | "ROLLBACK_IN_PROGRESS" | "STOP_REQUESTED" => {}
                    other => return Err(format!("the deployment ended as {other}")),
                },
                _ => {}
            }
            self.ctx.sh.sleep(10);
        }
        Err("the new version was not ready within 30 minutes".into())
    }

    fn update(&self, container: &Value) -> CliResult {
        let before = self.deployment("before")?.map(|d| d.0);
        let input = json!({"serviceArn": self.service_arn(), "primaryContainer": container, "healthCheckPath": chyabrung_core::health::HEALTH_PATH});
        self.call(&["ecs", "update-express-gateway-service", "--cli-input-json", &input.to_string()])?;
        self.wait(before.as_deref())
    }

    fn create(&self, container: &Value, execution: &str, infrastructure: &str) -> CliResult {
        let aws = &self.ctx.cfg.aws;
        let mut input = json!({
            "serviceName": self.ctx.name,
            "cluster": "default",
            "executionRoleArn": execution,
            "infrastructureRoleArn": infrastructure,
            "healthCheckPath": chyabrung_core::health::HEALTH_PATH,
            "primaryContainer": container,
            "cpu": aws.cpu,
            "memory": aws.memory,
            "scalingTarget": {"minTaskCount": aws.min, "maxTaskCount": aws.max},
        });
        if let Some(role) = &aws.task_role {
            input["taskRoleArn"] = json!(role);
        }
        if !aws.subnets.is_empty() {
            input["networkConfiguration"] = json!({"subnets": aws.subnets});
            if !aws.security_groups.is_empty() {
                input["networkConfiguration"]["securityGroups"] = json!(aws.security_groups);
            }
        }
        let input = input.to_string();
        let mut tries = 0;
        while let Err(e) = self.call(&["ecs", "create-express-gateway-service", "--cli-input-json", &input]) {
            // New roles take up to a minute to work everywhere.
            tries += 1;
            if tries == 5 || !e.contains("assume") {
                return Err(e);
            }
            self.ctx.sh.sleep(15);
        }
        self.wait(None)
    }

    fn releases(&self) -> CliResult<Vec<String>> {
        let example = json!({"imageDetails": [{"imageTags": ["20260101000000"]}, {"imageTags": ["20260102000000"]}]});
        let Some(v) = self.find(&["ecr", "describe-images", "--repository-name", &self.ctx.name], example)? else { return Ok(Vec::new()) };
        let images = v["imageDetails"].as_array().cloned().unwrap_or_default();
        let tags: Vec<String> = images.iter().filter_map(|i| i["imageTags"].as_array()).flatten().filter_map(|t| t.as_str().map(str::to_owned)).collect();
        Ok(sorted_releases(tags.iter().map(String::as_str)))
    }

    /// Delete images, best effort: they only cost storage.
    fn remove<'r>(&self, releases: impl IntoIterator<Item = &'r str>) {
        for r in releases {
            let _ = self.call(&["ecr", "batch-delete-image", "--repository-name", &self.ctx.name, "--image-ids", &format!("imageTag={r}")]);
        }
    }
}

trait NoneOrEmpty {
    fn is_none_or_empty(&self) -> bool;
}

impl NoneOrEmpty for Option<&Vec<Value>> {
    fn is_none_or_empty(&self) -> bool {
        !self.is_some_and(|v| !v.is_empty())
    }
}

fn text(v: &Value) -> CliResult<String> {
    v.as_str().map(str::to_owned).ok_or_else(|| "unexpected answer from `aws`".to_string())
}

/// The configuration deployed last.
fn newest(service: &Value) -> &Value {
    let all = service["activeConfigurations"].as_array().map(Vec::as_slice).unwrap_or_default();
    all.iter().max_by_key(|c| created(c)).unwrap_or(&Value::Null)
}

/// `createdAt`: ISO 8601 in one time zone, or seconds.
fn created(v: &Value) -> String {
    match &v["createdAt"] {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn latest_deployment(v: &Value) -> Option<(String, String)> {
    let d = v["serviceDeployments"].as_array()?.iter().max_by_key(|d| created(d))?;
    Some((d["serviceDeploymentArn"].as_str()?.into(), d["status"].as_str()?.into()))
}

fn live(service: &Value) -> Option<String> {
    let image = newest(service)["primaryContainer"]["image"].as_str()?;
    sorted_releases(image.rsplit(':').next()).pop()
}

fn url(service: &Value) -> String {
    let paths = newest(service)["ingressPaths"].as_array().cloned().unwrap_or_default();
    let endpoint = paths.iter().find(|p| p["accessType"] == "PUBLIC").or(paths.first()).and_then(|p| p["endpoint"].as_str()).unwrap_or_default().to_string();
    if endpoint.is_empty() || endpoint.contains("://") {
        endpoint
    } else {
        format!("https://{endpoint}")
    }
}

/// `container` running another release.
fn with_release(container: &Value, image: &str, release: &str) -> Value {
    let mut c = container.clone();
    c["image"] = json!(image);
    let mut environment: Vec<Value> = c["environment"].as_array().cloned().unwrap_or_default();
    environment.retain(|e| e["name"] != "APP_RELEASE" && e["name"] != "TRUST_PROXY");
    environment.push(json!({"name": "APP_RELEASE", "value": release}));
    // The load balancer appends to this header, and passes X-Real-IP on unchecked.
    environment.push(json!({"name": "TRUST_PROXY", "value": "x-forwarded-for"}));
    c["environment"] = Value::Array(environment);
    c
}

pub fn deploy(ctx: &mut Ctx, release: &str) -> CliResult {
    ctx.load_env(Target::Aws)?;
    ctx.check_env(Target::Aws)?;
    let aws = Aws::new(ctx)?;
    println!("  account {}, region {}", aws.account, aws.region);
    ctx.build_image(release, Some("linux/amd64"))?;
    aws.push(release)?;
    let secrets = aws.store_settings()?;
    let (execution, infrastructure) = aws.roles()?;
    aws.create_log_group()?;
    let container = with_release(
        &json!({
            "containerPort": PORT,
            "awsLogsConfiguration": {"logGroup": aws.log_group(), "logStreamPrefix": "app"},
            "secrets": secrets,
        }),
        &aws.image(release),
        release,
    );
    let service = aws.service()?;
    if ctx.migrations {
        step("running migrations");
        aws.migrate(&container, &execution, service.as_ref(), "run").inspect_err(|_| aws.remove([release]))?;
    }
    let result = match &service {
        Some(_) => aws.update(&container),
        None => aws.create(&container, &execution, &infrastructure),
    };
    if let Err(e) = result {
        aws.show_logs();
        let Some(old) = service.as_ref() else { return Err(e) };
        step("going back to the version from before");
        aws.update(&newest(old)["primaryContainer"]).map_err(|again| format!("{e}\n  going back failed too: {again}"))?;
        aws.remove([release]);
        return Err(format!("{e}\n  the version from before is live"));
    }
    aws.remove(outdated(&aws.releases()?, release, ctx.cfg.keep));
    ctx.prune_images(release);
    let url = aws.service()?.map(|s| url(&s)).unwrap_or_default();
    done(ctx, &format!("deployed {release} → {url}"))
}

pub fn rollback(ctx: &Ctx, to: Option<&str>, migrations: u32) -> CliResult {
    let aws = Aws::new(ctx)?;
    let service = aws.service()?.ok_or("nothing is deployed yet")?;
    let live = live(&service).ok_or("the running image was not deployed by `chy deploy`")?;
    let to = previous(&aws.releases()?, &live, to)?;
    let config = newest(&service);
    let container = &config["primaryContainer"];
    if migrations > 0 {
        step("undoing migrations");
        aws.migrate(container, &text(&config["executionRoleArn"])?, Some(&service), &format!("rollback:{migrations}"))?;
    }
    aws.update(&with_release(container, &aws.image(&to), &to))?;
    aws.remove([live.as_str()]);
    done(ctx, &format!("{to} is live; {live} was removed"))
}

pub fn releases(ctx: &Ctx) -> CliResult<(Vec<String>, Option<String>)> {
    let aws = Aws::new(ctx)?;
    Ok((aws.releases()?, aws.service()?.as_ref().and_then(live)))
}

#[cfg(test)]
mod tests {
    use super::super::tests::ctx;
    use super::*;

    #[test]
    fn visitors_are_told_apart_behind_the_load_balancer() {
        let once = with_release(&json!({}), "img", "1");
        let twice = with_release(&once, "img", "2");
        assert_eq!(twice["environment"], json!([{"name": "APP_RELEASE", "value": "2"}, {"name": "TRUST_PROXY", "value": "x-forwarded-for"}]));
    }

    #[test]
    fn reads_the_newest_configuration() {
        let s = json!({"activeConfigurations": [
            {"createdAt": "2026-01-01T00:00:00Z", "primaryContainer": {"image": "r/shop:20260101000000"}},
            {"createdAt": "2026-01-02T00:00:00Z", "primaryContainer": {"image": "r/shop:20260102000000"}, "ingressPaths": [{"accessType": "PUBLIC", "endpoint": "x.on.aws"}]},
        ]});
        assert_eq!(live(&s).as_deref(), Some("20260102000000"));
        assert_eq!(url(&s), "https://x.on.aws");
        assert_eq!(live(&json!({})), None);
        let d = json!({"serviceDeployments": [
            {"serviceDeploymentArn": "b", "status": "PENDING", "createdAt": "2026-01-02"},
            {"serviceDeploymentArn": "a", "status": "SUCCESSFUL", "createdAt": "2026-01-01"},
        ]});
        assert_eq!(latest_deployment(&d), Some(("b".into(), "PENDING".into())));
    }

    #[test]
    fn deploy_keeps_secrets_out_of_the_commands() {
        let c = ctx("", "DATABASE_URL=postgres://u:hunter2@db.example.com/shop\nEMPTY=");
        let aws = Aws::new(&c).unwrap();
        let secrets = aws.store_settings().unwrap();
        assert_eq!(secrets[0]["valueFrom"], "arn:aws:ssm:us-east-1:123456789012:parameter/chyabrung/shop/DATABASE_URL");
        assert_eq!(secrets.as_array().unwrap().len(), 1);
        assert!(!c.sh.shown().contains("hunter2"));
    }

    #[test]
    fn rollback_undoes_migrations_with_the_newer_image() {
        let c = ctx("", "");
        rollback(&c, None, 1).unwrap();
        let s = c.sh.shown();
        let undo = s.find("register-task-definition").unwrap();
        let update = s.find("update-express-gateway-service").unwrap();
        assert!(undo < update, "{s}");
        assert!(s[undo..update].contains("shop:20260102000000") && s[undo..update].contains("rollback:1"), "{s}");
        assert!(s[update..].contains("shop:20260101000000"), "{s}");
    }
}
