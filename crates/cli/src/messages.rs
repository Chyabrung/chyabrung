//! `chy make:messages`: the messages an app exchanges with other services.

use crate::two_factor::{edit, insert_after};
use crate::util::{package_name, step, write_new, CliResult};
use std::path::Path;

const MESSAGES: &str = r#"use chyabrung::prelude::*;

pub fn messages(messages: &mut Messages) {
    messages.answer("greetings.hello", hello);
    messages.on("greetings.sent", sent);
}

#[derive(Deserialize, Validate)]
pub struct Hello {
    #[validate(required)]
    pub name: String,
}

async fn hello(input: Hello) -> Result<String> {
    service::emit("greetings.sent", data! { name: &input.name }).await?;
    Ok(format!("Hello {}", input.name))
}

async fn sent(input: Hello) {
    println!("Greeted {}", input.name);
}
"#;

/// `chy make:messages`
pub fn make() -> CliResult {
    if !Path::new("src/lib.rs").exists() {
        return Err("no src/lib.rs here: run `chy make:messages` inside a Chyabrung app".into());
    }
    let name = package_name()?;
    write_new(Path::new("src/messages.rs"), MESSAGES)?;
    crate::make::declare_mod("messages")?;
    if !has_feature()? {
        step("enabling the chyabrung feature: services");
        crate::util::run(std::process::Command::new("cargo").args(["add", "chyabrung", "--features", "services"]))?;
    }
    if !edit("src/lib.rs", |src| connect(src, &name))? {
        println!("  add it to your App in src/lib.rs: `.service(Service::new(\"{name}\", messages::messages))`");
    }
    println!("  next: set MESSAGES_URL in .env, such as redis://127.0.0.1:6379; without it, messages stay inside the app");
    Ok(())
}

fn has_feature() -> CliResult<bool> {
    let manifest: toml::Table = std::fs::read_to_string("Cargo.toml").map_err(|e| format!("Cargo.toml: {e}"))?.parse().map_err(|e| format!("Cargo.toml can't be read: {e}"))?;
    let features = manifest.get("dependencies").and_then(|d| d.get("chyabrung")).and_then(|c| c.get("features")).and_then(|f| f.as_array());
    let on = ["services", "nats", "mqtt", "rabbitmq", "kafka", "grpc", "full"];
    Ok(features.into_iter().flatten().filter_map(|f| f.as_str()).any(|f| on.contains(&f)))
}

fn connect(src: &str, name: &str) -> Option<String> {
    insert_after(src, "\n        .routes(routes::routes)", &format!("\n        .service(Service::new(\"{name}\", messages::messages))"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connects_the_starter() {
        let lib = include_str!("../starter/src/lib.rs");
        let connected = connect(lib, "shop").unwrap();
        assert!(connected.contains(".routes(routes::routes)\n        .service(Service::new(\"shop\", messages::messages))"));
    }
}
