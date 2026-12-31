//! What the server logs is written completely and in order, also at the end.

use chyabrung_core::prelude::*;
use std::process::Command;

const CHILD: &str = "CHY_TEST_LOGGING";

#[tokio::test]
async fn child() {
    let Ok(how) = std::env::var(CHILD) else { return };
    let app = App::new().middleware(logger()).routes(|route| {
        route.get("/{n}", |Path(n): Path<u32>| async move { n.to_string() });
    });
    let service = app.into_service().unwrap();
    tracing::info!("before");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let requests = service.clone();
    let work = async move {
        for n in 0..500 {
            let req = http::Request::builder().uri(format!("/{n}")).body(chyabrung_core::Body::empty()).unwrap();
            requests.call(req).await;
        }
        if how == "exit" {
            tracing::error!("fatal");
            std::process::exit(0);
        }
    };
    chyabrung_core::app::serve(listener, service, work).await.unwrap();
    tracing::info!("after");
    std::process::exit(0);
}

fn log_of(how: &str) -> Vec<serde_json::Value> {
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "child", "--nocapture"])
        .envs([(CHILD, how), ("APP_ENV", "production"), ("RUST_LOG", "info")])
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    text.lines().filter(|l| l.starts_with('{')).map(|l| serde_json::from_str(l).unwrap()).collect()
}

#[test]
fn no_line_is_lost() {
    for (how, last) in [("stop", "after"), ("exit", "fatal")] {
        let log = log_of(how);
        let messages: Vec<&str> = log.iter().map(|l| l["fields"]["message"].as_str().unwrap()).collect();
        assert_eq!((messages[0], *messages.last().unwrap()), ("before", last));
        let requests: Vec<_> = log.iter().filter(|l| l["target"] == "chyabrung::http").collect();
        assert_eq!(requests.len(), 500, "{how}");
        for (n, line) in requests.iter().enumerate() {
            assert_eq!(line["spans"][0]["path"], format!("/{n}"));
            assert!(line.get("span").is_none());
        }
    }
}
