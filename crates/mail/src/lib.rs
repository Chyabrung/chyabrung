//! # chyabrung-mail
//!
//! Send mail over SMTP with optional templates.
//!
//! ```no_run
//! use chyabrung_mail::{Mailer, Mail, Templates};
//! # async fn run() -> chyabrung_core::Result<()> {
//! let mailer = Mailer::from_env()?; // MAIL_MAILER, MAIL_HOST, MAIL_PORT, MAIL_FROM_ADDRESS, ...
//! let templates = Templates::new().add("welcome", "Welcome, {{ name }}!", "<h1>Hi {{ name }} 🥁</h1>");
//! let mail = Mail::new()
//!     .to("ann@example.com")
//!     .template(&templates, "welcome", serde_json::json!({ "name": "Ann" }))?;
//! mailer.send(mail).await?;
//! # Ok(()) }
//! ```
//!
//! For tests use [`Mailer::memory`] and inspect [`Mailer::sent`].

#![warn(missing_docs)]
#![forbid(unsafe_code)]

use chyabrung_core::{Error, Result};
use lettre::message::{header::ContentType, Attachment, Mailbox, MultiPart, SinglePart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use serde::Serialize;
use std::sync::{Arc, Mutex};

/// An email message under construction.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Mail {
    /// Sender (defaults to the mailer's `from`).
    pub from: Option<String>,
    /// Recipients.
    pub to: Vec<String>,
    /// CC recipients.
    pub cc: Vec<String>,
    /// BCC recipients.
    pub bcc: Vec<String>,
    /// Reply-To.
    pub reply_to: Option<String>,
    /// Subject.
    pub subject: String,
    /// Plain-text body.
    pub text: Option<String>,
    /// HTML body.
    pub html: Option<String>,
    /// Attachments: (filename, content type, bytes).
    pub attachments: Vec<(String, String, Vec<u8>)>,
}

impl Mail {
    /// An empty mail.
    pub fn new() -> Self {
        Self::default()
    }
    /// Set the sender.
    pub fn from(mut self, addr: impl Into<String>) -> Self {
        self.from = Some(addr.into());
        self
    }
    /// Add a recipient.
    pub fn to(mut self, addr: impl Into<String>) -> Self {
        self.to.push(addr.into());
        self
    }
    /// Add a CC.
    pub fn cc(mut self, addr: impl Into<String>) -> Self {
        self.cc.push(addr.into());
        self
    }
    /// Add a BCC.
    pub fn bcc(mut self, addr: impl Into<String>) -> Self {
        self.bcc.push(addr.into());
        self
    }
    /// Set Reply-To.
    pub fn reply_to(mut self, addr: impl Into<String>) -> Self {
        self.reply_to = Some(addr.into());
        self
    }
    /// Set the subject.
    pub fn subject(mut self, s: impl Into<String>) -> Self {
        self.subject = s.into();
        self
    }
    /// Set the text body.
    pub fn text(mut self, body: impl Into<String>) -> Self {
        self.text = Some(body.into());
        self
    }
    /// Set the HTML body.
    pub fn html(mut self, body: impl Into<String>) -> Self {
        self.html = Some(body.into());
        self
    }
    /// Attach a file.
    pub fn attach(mut self, filename: impl Into<String>, content_type: impl Into<String>, data: Vec<u8>) -> Self {
        self.attachments.push((filename.into(), content_type.into(), data));
        self
    }
    /// Render subject, text and HTML from a named template.
    pub fn template(mut self, templates: &Templates, name: &str, ctx: impl Serialize) -> Result<Self> {
        let r = templates.render(name, ctx)?;
        self.subject = r.subject;
        self.html = r.html;
        if r.text.is_some() {
            self.text = r.text;
        }
        Ok(self)
    }

    fn build(&self, default_from: &str) -> Result<Message> {
        let parse = |a: &str| -> Result<Mailbox> {
            a.parse::<Mailbox>().map_err(|e| Error::bad_request(format!("Invalid email address `{a}`: {e}")))
        };
        if self.to.is_empty() {
            return Err(Error::bad_request("Mail has no recipients"));
        }
        let mut b = Message::builder().from(parse(self.from.as_deref().unwrap_or(default_from))?).subject(&self.subject);
        for t in &self.to {
            b = b.to(parse(t)?);
        }
        for t in &self.cc {
            b = b.cc(parse(t)?);
        }
        for t in &self.bcc {
            b = b.bcc(parse(t)?);
        }
        if let Some(r) = &self.reply_to {
            b = b.reply_to(parse(r)?);
        }
        let body = match (&self.text, &self.html) {
            (Some(t), Some(h)) => MultiPart::alternative_plain_html(t.clone(), h.clone()),
            (None, Some(h)) => MultiPart::alternative_plain_html(strip_tags(h), h.clone()),
            (Some(t), None) => MultiPart::mixed().singlepart(SinglePart::plain(t.clone())),
            (None, None) => MultiPart::mixed().singlepart(SinglePart::plain(String::new())),
        };
        let mut mixed = MultiPart::mixed().multipart(body);
        for (name, ct, data) in &self.attachments {
            let ct = ContentType::parse(ct).unwrap_or(ContentType::TEXT_PLAIN);
            mixed = mixed.singlepart(Attachment::new(name.clone()).body(data.clone(), ct));
        }
        b.multipart(mixed).map_err(|e| Error::internal(format!("Could not build email: {e}")))
    }
}

/// A crude HTML → text fallback.
fn strip_tags(html: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.trim().to_string()
}

/// A rendered template.
#[derive(Debug, Clone)]
pub struct Rendered {
    /// Subject line.
    pub subject: String,
    /// HTML body.
    pub html: Option<String>,
    /// Text body.
    pub text: Option<String>,
}

/// Mail templates (Jinja syntax via minijinja).
#[derive(Clone)]
pub struct Templates {
    env: Arc<minijinja::Environment<'static>>,
    /// Templates that failed to compile, by name, with the error message.
    errors: Arc<std::collections::HashMap<String, String>>,
}

impl std::fmt::Debug for Templates {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Templates").finish_non_exhaustive()
    }
}

impl Default for Templates {
    fn default() -> Self {
        Self::new()
    }
}

impl Templates {
    /// No templates.
    pub fn new() -> Self {
        Self { env: Arc::new(minijinja::Environment::new()), errors: Arc::default() }
    }

    /// Compile one part (`<name>.<part>`). Syntax errors are logged and kept,
    /// so `render` reports them instead of a confusing "not found".
    fn add_part(&mut self, name: &str, part: &str, source: String) -> std::result::Result<(), String> {
        let full = format!("{name}.{part}");
        match Arc::make_mut(&mut self.env).add_template_owned(full.clone(), source) {
            Ok(()) => Ok(()),
            Err(e) => {
                let msg = format!("Mail template `{full}` has an error: {e}");
                tracing::error!("{msg}");
                Arc::make_mut(&mut self.errors).insert(name.to_string(), msg.clone());
                Err(msg)
            }
        }
    }

    /// Add a template with a subject and HTML body.
    pub fn add(mut self, name: &str, subject: &str, html: &str) -> Self {
        let _ = self.add_part(name, "subject", subject.to_string());
        let _ = self.add_part(name, "html", html.to_string());
        self
    }

    /// Add a plain-text body for a template.
    pub fn add_text(mut self, name: &str, text: &str) -> Self {
        let _ = self.add_part(name, "text", text.to_string());
        self
    }

    /// Load templates from a directory: `<name>.html`, optional `<name>.txt`, and
    /// the subject from the first line if it starts with `Subject:`.
    pub fn from_dir(dir: impl AsRef<std::path::Path>) -> Result<Self> {
        let mut t = Self::new();
        let dir = dir.as_ref();
        let entries = std::fs::read_dir(dir)
            .map_err(|e| Error::internal(format!("Cannot read mail templates in {}: {e}", dir.display())))?;
        for e in entries.flatten() {
            let path = e.path();
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()).map(str::to_owned) else { continue };
            let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("");
            let content = std::fs::read_to_string(&path)?;
            let (subject, body) = match content.strip_prefix("Subject:") {
                Some(rest) => {
                    let (s, b) = rest.split_once('\n').unwrap_or((rest, ""));
                    (Some(s.trim().to_string()), b.to_string())
                }
                None => (None, content),
            };
            let part = match ext {
                "html" => "html",
                "txt" => "text",
                _ => continue,
            };
            t.add_part(&stem, part, body).map_err(Error::internal)?;
            if let Some(s) = subject {
                t.add_part(&stem, "subject", s).map_err(Error::internal)?;
            }
        }
        Ok(t)
    }

    /// Render a template.
    pub fn render(&self, name: &str, ctx: impl Serialize) -> Result<Rendered> {
        if let Some(msg) = self.errors.get(name) {
            return Err(Error::internal(msg.clone()));
        }
        let ctx = minijinja::Value::from_serialize(&ctx);
        let render = |part: &str| -> Result<Option<String>> {
            match self.env.get_template(&format!("{name}.{part}")) {
                Ok(t) => t
                    .render(&ctx)
                    .map(Some)
                    .map_err(|e| Error::internal(format!("Mail template `{name}.{part}` failed: {e}"))),
                Err(_) => Ok(None),
            }
        };
        let html = render("html")?;
        let text = render("text")?;
        if html.is_none() && text.is_none() {
            return Err(Error::internal(format!("Mail template `{name}` not found")));
        }
        Ok(Rendered { subject: render("subject")?.unwrap_or_default(), html, text })
    }
}

#[derive(Clone)]
enum Transport {
    Smtp(AsyncSmtpTransport<Tokio1Executor>),
    Log,
    Memory(Arc<Mutex<Vec<Mail>>>),
}

/// Sends mail. Cheap to clone; register with `App::state(mailer)`.
#[derive(Clone)]
pub struct Mailer {
    transport: Transport,
    from: String,
}

impl std::fmt::Debug for Mailer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let kind = match self.transport {
            Transport::Smtp(_) => "smtp",
            Transport::Log => "log",
            Transport::Memory(_) => "memory",
        };
        f.debug_struct("Mailer").field("transport", &kind).field("from", &self.from).finish()
    }
}

/// SMTP encryption mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encryption {
    /// Implicit TLS (port 465).
    Tls,
    /// STARTTLS (port 587).
    StartTls,
    /// No encryption (local dev servers like Mailpit).
    None,
}

impl Mailer {
    /// An SMTP mailer.
    pub fn smtp(
        host: &str,
        port: u16,
        credentials: Option<(String, String)>,
        encryption: Encryption,
        from: &str,
    ) -> Result<Self> {
        let builder = match encryption {
            Encryption::Tls => AsyncSmtpTransport::<Tokio1Executor>::relay(host),
            Encryption::StartTls => AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(host),
            Encryption::None => Ok(AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(host)),
        }
        .map_err(|e| Error::internal(format!("Invalid SMTP host `{host}`: {e}")))?;
        let mut builder = builder.port(port);
        if let Some((u, p)) = credentials {
            builder = builder.credentials(Credentials::new(u, p));
        }
        Ok(Self { transport: Transport::Smtp(builder.build()), from: from.into() })
    }

    /// Configure from env: `MAIL_MAILER` (`smtp`|`log`|`memory`), `MAIL_SCHEME`
    /// (`smtps` for implicit TLS on 465; otherwise STARTTLS, or plain SMTP for
    /// a local catcher on `127.0.0.1` / `localhost`), `MAIL_HOST`, `MAIL_PORT`,
    /// `MAIL_USERNAME`, `MAIL_PASSWORD`, `MAIL_FROM_ADDRESS` and
    /// `MAIL_FROM_NAME`. Empty values and `null` count as unset.
    pub fn from_env() -> Result<Self> {
        chyabrung_core::config::load_dotenv();
        let var = chyabrung_core::config::env_value;
        let addr = var("MAIL_FROM_ADDRESS").unwrap_or_else(|| "no-reply@localhost".into());
        let from = match var("MAIL_FROM_NAME") {
            Some(name) => format!("{} <{addr}>", name.replace(['<', '>', '"'], "")),
            None => addr,
        };
        match var("MAIL_MAILER").as_deref().unwrap_or("smtp") {
            "log" => return Ok(Self::log(&from)),
            "memory" => return Ok(Self::memory(&from)),
            _ => {}
        }
        let Some(host) = var("MAIL_HOST") else {
            tracing::warn!("MAIL_HOST not set; mail will be logged instead of sent");
            return Ok(Self::log(&from));
        };
        let local = matches!(var("MAIL_HOST").as_deref(), Some("127.0.0.1" | "localhost"));
        let enc = match var("MAIL_SCHEME").as_deref() {
            Some("smtps") => Encryption::Tls,
            // A local catcher (Mailpit, MailHog) speaks plain SMTP.
            None if local => Encryption::None,
            _ => Encryption::StartTls,
        };
        let default_port = match enc {
            Encryption::Tls => 465,
            Encryption::StartTls => 587,
            Encryption::None => 25,
        };
        let port = var("MAIL_PORT").and_then(|p| p.parse().ok()).unwrap_or(default_port);
        let creds = match (var("MAIL_USERNAME"), var("MAIL_PASSWORD")) {
            (Some(u), Some(p)) => Some((u, p)),
            _ => None,
        };
        Self::smtp(&host, port, creds, enc, &from)
    }

    /// A mailer that logs messages instead of sending.
    pub fn log(from: &str) -> Self {
        Self { transport: Transport::Log, from: from.into() }
    }

    /// A mailer that stores messages in memory (for tests).
    pub fn memory(from: &str) -> Self {
        Self { transport: Transport::Memory(Arc::new(Mutex::new(Vec::new()))), from: from.into() }
    }

    /// Messages captured by a memory mailer.
    pub fn sent(&self) -> Vec<Mail> {
        match &self.transport {
            Transport::Memory(m) => match m.lock() {
                Ok(g) => g.clone(),
                Err(p) => p.into_inner().clone(),
            },
            _ => Vec::new(),
        }
    }

    /// Send a message.
    pub async fn send(&self, mail: Mail) -> Result<()> {
        let message = mail.build(&self.from)?;
        match &self.transport {
            Transport::Smtp(t) => t
                .send(message)
                .await
                .map(|_| ())
                .map_err(|e| Error::new(http_status(), format!("SMTP send failed: {e}")).with_source(e)),
            Transport::Log => {
                tracing::info!(to = ?mail.to, subject = %mail.subject, "📧 mail (log transport)");
                Ok(())
            }
            Transport::Memory(m) => {
                match m.lock() {
                    Ok(mut g) => g.push(mail),
                    Err(p) => p.into_inner().push(mail),
                }
                Ok(())
            }
        }
    }

    /// Check the SMTP connection.
    pub async fn test_connection(&self) -> Result<bool> {
        match &self.transport {
            Transport::Smtp(t) => t.test_connection().await.map_err(|e| Error::unavailable(format!("SMTP: {e}"))),
            _ => Ok(true),
        }
    }
}

fn http_status() -> chyabrung_core::reexports::http::StatusCode {
    chyabrung_core::reexports::http::StatusCode::BAD_GATEWAY
}

/// `mailer: Mailer` in a handler: the one registered with `.state(...)`.
impl chyabrung_core::FromRequestParts for Mailer {
    async fn from_request_parts(parts: &mut chyabrung_core::reexports::http::request::Parts) -> chyabrung_core::Result<Self> {
        chyabrung_core::extract::state_from_parts(parts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn templates_and_memory_mailer() {
        let t = Templates::new().add("welcome", "Welcome {{ name }}", "<p>Hello <b>{{ name }}</b></p>");
        let mail = Mail::new().to("ann@example.com").template(&t, "welcome", serde_json::json!({"name": "Ann"})).unwrap();
        assert_eq!(mail.subject, "Welcome Ann");
        assert_eq!(mail.html.as_deref(), Some("<p>Hello <b>Ann</b></p>"));
        let m = Mailer::memory("App <app@example.com>");
        m.send(mail.clone()).await.unwrap();
        assert_eq!(m.sent(), vec![mail]);
    }

    #[test]
    fn builds_mime_with_attachment() {
        let msg = Mail::new()
            .to("a@example.com")
            .subject("Hi")
            .html("<b>x</b>")
            .attach("a.txt", "text/plain", b"hello".to_vec())
            .build("App <app@example.com>")
            .unwrap();
        let raw = String::from_utf8(msg.formatted()).unwrap();
        assert!(raw.contains("Subject: Hi"));
        assert!(raw.contains("multipart/alternative"));
        assert!(raw.contains("a.txt"));
    }

    #[test]
    fn rejects_bad_address_and_no_recipients() {
        assert!(Mail::new().to("not an email").build("a@b.co").is_err());
        assert!(Mail::new().build("a@b.co").is_err());
    }

    #[test]
    fn templates_from_dir() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("reset.html"), "Subject: Reset your password\n<a href=\"{{ url }}\">Reset</a>").unwrap();
        let t = Templates::from_dir(d.path()).unwrap();
        let r = t.render("reset", serde_json::json!({"url": "reset-token-123"})).unwrap();
        assert_eq!(r.subject, "Reset your password");
        assert!(r.html.unwrap().contains("reset-token-123"));
    }

    #[test]
    fn template_syntax_errors_are_reported() {
        let t = Templates::new().add("broken", "Hi", "{% if x %}never closed");
        let err = t.render("broken", serde_json::json!({})).unwrap_err();
        assert!(err.message().contains("has an error"), "{}", err.message());

        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("bad.html"), "{{ unclosed").unwrap();
        assert!(Templates::from_dir(d.path()).is_err());
    }
}
