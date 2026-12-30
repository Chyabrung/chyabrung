//! `chy make:schedule`, `chy schedule:list` and `chy schedule:run`.
//!
//! The app is started with `CHY_SCHEDULE`; `App::listen` then answers and
//! exits before binding a port.

use crate::two_factor::{edit, insert_after};
use crate::util::{ok, step, write_new, CliResult};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::Command;

const SCHEDULE: &str = r#"use chyabrung::prelude::*;

pub fn schedule(schedule: &mut Schedule) {
    schedule.call(good_morning).daily_at("08:00");
}

async fn good_morning() -> Result<()> {
    println!("Good morning!");
    Ok(())
}
"#;

/// `chy make:schedule`
pub fn make() -> CliResult {
    if !Path::new("src/lib.rs").exists() {
        return Err("no src/lib.rs here: run `chy make:schedule` inside a Chyabrung app".into());
    }
    write_new(Path::new("src/schedule.rs"), SCHEDULE)?;
    crate::make::declare_mod("schedule")?;
    if !edit("src/lib.rs", connect)? {
        println!("  add it to your App in src/lib.rs: `.schedule(schedule::schedule)`");
    }
    println!("  next: `chy schedule:list` shows the tasks; they run while the app runs");
    Ok(())
}

fn connect(src: &str) -> Option<String> {
    insert_after(src, "\n        .routes(routes::routes)", "\n        .schedule(schedule::schedule)")
}

#[derive(Serialize, Deserialize)]
struct Task {
    name: String,
    when: String,
    timezone: String,
    next: Option<String>,
}

/// `chy schedule:list`
pub fn list(features: Option<&str>, json: bool) -> CliResult {
    crate::util::package_name()?;
    step("building the app to read its schedule");
    let exe = crate::dev::cargo_build(crate::dev::Profile::Dev, features)?;
    let tasks: Vec<Task> = crate::routes::ask(&exe, "schedule:list", "CHY_SCHEDULE", "CHY_SCHEDULE_JSON:")?;
    if json {
        println!("{}", serde_json::to_string_pretty(&tasks).map_err(|e| e.to_string())?);
    } else if tasks.is_empty() {
        println!("the schedule has no tasks");
    } else {
        print!("{}", table(&tasks));
    }
    Ok(())
}

fn table(tasks: &[Task]) -> String {
    let mut rows = vec![["TASK", "WHEN", "TIMEZONE", "NEXT RUN"].map(String::from)];
    rows.extend(tasks.iter().map(|t| [t.name.clone(), t.when.clone(), t.timezone.clone(), t.next.clone().unwrap_or_else(|| "never".into())]));
    let width = |i: usize| rows.iter().map(|r| r[i].chars().count()).max().unwrap_or(0);
    let (a, b, c) = (width(0), width(1), width(2));
    let line = |r: &[String; 4]| format!("{:<a$}  {:<b$}  {:<c$}  {}\n", r[0], r[1], r[2], r[3]);
    rows.iter().map(line).collect()
}

/// `chy schedule:run clean_up`
pub fn run(name: &str, features: Option<&str>) -> CliResult {
    crate::util::package_name()?;
    step("building the app");
    let exe = crate::dev::cargo_build(crate::dev::Profile::Dev, features)?;
    let status = Command::new(&exe)
        .env("CHY_SCHEDULE", format!("run:{name}"))
        .env("APP_ENV", std::env::var("APP_ENV").unwrap_or_else(|_| "development".into()))
        .status()
        .map_err(|e| format!("failed to start {}: {e}", exe.display()))?;
    if !status.success() {
        return Err(format!("`{name}` did not run to its end (see above)"));
    }
    ok(&format!("ran {name}"));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connects_the_schedule_of_a_new_app() {
        let lib = include_str!("../starter/src/lib.rs").replace("\r\n", "\n");
        assert!(connect(&lib).unwrap().contains(".routes(routes::routes)\n        .schedule(schedule::schedule)\n"));
    }

    #[test]
    fn lists_tasks() {
        let task = Task { name: "clean_up".into(), when: "0 0 * * *".into(), timezone: "UTC".into(), next: None };
        assert_eq!(table(&[task]), "TASK      WHEN       TIMEZONE  NEXT RUN\nclean_up  0 0 * * *  UTC       never\n");
    }
}
