//! Mail sent from controllers: the memory mailer, templates with a layout,
//! and a real SMTP conversation with a tiny local SMTP server.

use chyabrung::mail::{Encryption, Templates};
use chyabrung::prelude::*;
use chyabrung_testing::TestClient;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

#[derive(Debug, Deserialize, Serialize, Validate)]
pub struct InviteRequest {
    #[validate(required, email)]
    pub email: String,
    #[validate(required)]
    pub name: String,
}

#[derive(Serialize)]
pub struct InviteMail {
    pub name: String,
}

impl Mailable for InviteMail {
    fn subject(&self) -> String {
        format!("You're invited, {}!", self.name)
    }
}

pub struct InviteController;

#[controller]
impl InviteController {
    /// Invite someone by email.
    async fn store(input: InviteRequest) -> Result<NoContent> {
        Mail::to(&input.email).send(InviteMail { name: input.name }).await?;
        Ok(NoContent)
    }

    /// Send a one-off message in the background.
    async fn ping() -> Result<NoContent> {
        Mail::to("ops@example.com").send_later(MailMessage::new("Ping").text("pong"))?;
        Ok(NoContent)
    }
}

fn templates() -> Templates {
    Templates::new()
        .add("layout.html", "<main>{% block content %}{% endblock %}</main>")
        .add(
            "invite_mail.html",
            "{% extends \"layout.html\" %}{% block content %}<p>Hi {{ name }}, <a href=\"https://x.test\">join</a></p>{% endblock %}",
        )
}

fn app(mailer: Mailer) -> App {
    App::bare().state(mailer.templates_from(templates())).routes(|route| {
        route.post("/invite", InviteController::store);
        route.post("/ping", InviteController::ping);
    })
}

#[tokio::test]
async fn controller_sends_mail() {
    let mailer = Mailer::memory("App <app@example.com>");
    let c = TestClient::new(app(mailer.clone()));

    c.post("/invite").json(&json!({ "email": "ann@example.com", "name": "Ann" })).send().await.assert_status(204);
    c.post("/invite").json(&json!({ "email": "not-an-email", "name": "Bob" })).send().await.assert_invalid("email");
    c.post("/ping").send().await.assert_status(204);

    let sent = mailer.sent();
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert_eq!(sent[0].to, ["ann@example.com"]);
    assert_eq!(sent[0].subject, "You're invited, Ann!");
    assert_eq!(sent[0].html.as_deref(), Some("<main><p>Hi Ann, <a href=\"https://x.test\">join</a></p></main>"));
    assert_eq!(sent[0].text.as_deref(), Some("Hi Ann, join (https://x.test)"));
    assert_eq!((sent[1].subject.as_str(), sent[1].text.as_deref()), ("Ping", Some("pong")));
}

/// A minimal SMTP server: accepts one message and returns the raw DATA.
async fn smtp_server() -> (u16, tokio::task::JoinHandle<String>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = tokio::spawn(async move {
        let (sock, _) = listener.accept().await.unwrap();
        let (r, mut w) = sock.into_split();
        let mut lines = BufReader::new(r).lines();
        w.write_all(b"220 test ESMTP\r\n").await.unwrap();
        let mut data = String::new();
        let mut in_data = false;
        while let Ok(Some(line)) = lines.next_line().await {
            if in_data {
                if line == "." {
                    in_data = false;
                    w.write_all(b"250 queued\r\n").await.unwrap();
                } else {
                    data.push_str(&line);
                    data.push('\n');
                }
                continue;
            }
            let cmd = line.to_ascii_uppercase();
            let reply: &[u8] = if cmd.starts_with("EHLO") {
                b"250-test\r\n250 OK\r\n"
            } else if cmd.starts_with("DATA") {
                in_data = true;
                b"354 go\r\n"
            } else if cmd.starts_with("QUIT") {
                w.write_all(b"221 bye\r\n").await.unwrap();
                break;
            } else {
                b"250 OK\r\n"
            };
            w.write_all(reply).await.unwrap();
        }
        data
    });
    (port, handle)
}

#[tokio::test]
async fn smtp_delivers_from_a_controller() {
    let (port, server) = smtp_server().await;
    let mailer = Mailer::smtp("127.0.0.1", port, None, Encryption::None, "App <app@example.com>").unwrap();
    let c = TestClient::new(app(mailer));
    c.post("/invite").json(&json!({ "email": "ann@example.com", "name": "Ann" })).send().await.assert_status(204);

    let raw = tokio::time::timeout(std::time::Duration::from_secs(10), server).await.unwrap().unwrap();
    assert!(raw.contains("Subject: You're invited, Ann!"), "{raw}");
    assert!(raw.contains("To: ann@example.com"), "{raw}");
    assert!(raw.contains("From: App <app@example.com>"), "{raw}");
    assert!(raw.contains("Hi Ann"), "{raw}");
}

#[tokio::test]
async fn send_later_returns_at_once_and_delivers() {
    let (port, server) = smtp_server().await;
    let mailer = Mailer::smtp("127.0.0.1", port, None, Encryption::None, "App <app@example.com>").unwrap();
    let c = TestClient::new(app(mailer));
    c.post("/ping").send().await.assert_status(204);
    let raw = tokio::time::timeout(std::time::Duration::from_secs(10), server).await.unwrap().unwrap();
    assert!(raw.contains("Subject: Ping"), "{raw}");
}

#[tokio::test]
async fn smtp_failure_is_a_502() {
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let mailer = Mailer::smtp("127.0.0.1", port, None, Encryption::None, "App <app@example.com>").unwrap();
    let c = TestClient::new(app(mailer));
    c.post("/invite").json(&json!({ "email": "ann@example.com", "name": "Ann" })).send().await.assert_status(502);
}
