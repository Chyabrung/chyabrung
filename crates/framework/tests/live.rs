//! Live updates between servers: two processes that only share Redis or PostgreSQL.

use chyabrung::futures_util::StreamExt;
use chyabrung::prelude::*;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const ROLE: &str = "CHY_TEST_LIVE_ROLE";

/// One server. It does nothing unless `two_servers` started it.
#[tokio::test]
async fn server() {
    let Ok(me) = std::env::var(ROLE) else { return };
    let other = if me == "a" { "b" } else { "a" };
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("views")).unwrap();
    std::fs::write(dir.path().join("views/long.chy.rs"), format!("<li>{{{{ who }}}} {}</li>", "ड".repeat(10_000))).unwrap();
    std::env::set_current_dir(dir.path()).unwrap();

    let mut events = live::listen("orders").into_response().into_body().into_data_stream();
    let (mut toast, mut long, mut own) = (false, false, 0);
    let mut sent = 0;
    let started = Instant::now();
    let mut done_at = None;
    while done_at.is_none_or(|at: Instant| at.elapsed() < Duration::from_secs(2)) {
        assert!(started.elapsed() < Duration::from_secs(30), "server {me}: toast {toast}, long {long}");
        live::toast("orders", &format!("from {me}"));
        live::toast("elsewhere", "not for us");
        live::append("orders", view("long", data! { who: format!("html {me}") })).unwrap();
        sent += 1;
        let until = tokio::time::Instant::now() + Duration::from_millis(200);
        while let Ok(Some(event)) = tokio::time::timeout_at(until, events.next()).await {
            let event = String::from_utf8(event.unwrap().to_vec()).unwrap();
            assert!(!event.contains("not for us"));
            toast |= event.contains(&format!("from {other}"));
            long |= event.contains(&format!("html {other}")) && event.contains(&"ड".repeat(10_000));
            own += usize::from(event.contains(&format!("from {me}")));
        }
        if toast && long && done_at.is_none() {
            done_at = Some(Instant::now());
        }
    }
    assert!(own <= sent, "own events are shown once, not again when they come back");
}

fn start(role: &str, connection: &str, url: (&str, &str)) -> Child {
    Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "server", "--nocapture"])
        .env(ROLE, role)
        .env("LIVE_CONNECTION", connection)
        .env(url.0, url.1)
        .stdout(Stdio::null())
        .spawn()
        .unwrap()
}

fn two_servers(connection: &str, url: (&str, &str)) {
    let servers = ["a", "b"].map(|role| start(role, connection, url));
    for mut server in servers {
        assert!(server.wait().unwrap().success());
    }
}

#[test]
fn over_postgres() {
    let Ok(url) = std::env::var("CHY_TEST_POSTGRES_URL") else {
        eprintln!("skipped: set CHY_TEST_POSTGRES_URL to run against PostgreSQL");
        return;
    };
    two_servers("pgsql", ("DATABASE_URL", &url));
}

#[test]
fn over_redis() {
    let Ok(url) = std::env::var("CHY_TEST_REDIS_URL") else {
        eprintln!("skipped: set CHY_TEST_REDIS_URL to run against Redis");
        return;
    };
    two_servers("redis", ("REDIS_URL", &url));
}
