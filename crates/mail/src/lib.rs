//! # chyabrung-mail
//!
//! Send email. Each kind of email is a struct (a [`Mailable`]) in
//! `src/mail/`, and its design is an HTML file in `templates/mail/`:
//!
//! ```ignore
//! // src/mail/welcome_mail.rs
//! #[derive(Serialize)]
//! pub struct WelcomeMail {
//!     pub name: String,
//!     pub url: String,
//! }
//!
//! impl Mailable for WelcomeMail {
//!     fn subject(&self) -> String {
//!         format!("Welcome, {}!", self.name)
//!     }
//! }
//! ```
//!
//! ```html
//! <!-- templates/mail/welcome_mail.html -->
//! {% extends "layout.html" %}
//! {% block content %}
//!   <h1>Hi {{ name }}</h1>
//!   <a href="{{ url }}">Open your account</a>
//! {% endblock %}
//! ```
//!
//! ```ignore
//! // anywhere: a controller, a job, a test
//! Mail::to(&user.email).send(WelcomeMail { name: user.name.clone(), url }).await?;
//! Mail::to(&user.email).send_later(WelcomeMail { .. });   // in the background
//! ```
//!
//! For a one-off message without a struct, send a [`MailMessage`]:
//! `Mail::to("ops@example.com").send(MailMessage::new("Disk full").text("...")).await?`.
//!
//! Configure with `MAIL_*` values in `.env` (see [`Mailer::from_env`]). In
//! tests, register a [`Mailer::memory`] and read [`Mailer::sent`].

#![warn(missing_docs)]
#![forbid(unsafe_code)]

use chyabrung_core::{Error, Result};
use lettre::message::{header::ContentType, Mailbox, MultiPart, SinglePart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::{AsyncSmtpTransport, AsyncTransport, Tokio1Executor};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

/// Where mail designs live, relative to the project folder.
pub const TEMPLATE_DIR: &str = "templates/mail";

// ---- mailables ---------------------------------------------------------------------

/// One kind of email: a struct whose fields fill its template.
///
/// ```ignore
/// #[derive(Serialize)]
/// pub struct OrderShipped {
///     pub name: String,
///     pub order_id: i64,
/// }
///
/// impl Mailable for OrderShipped {
///     fn subject(&self) -> String {
///         format!("Order #{} is on its way", self.order_id)
///     }
/// }
/// ```
///
/// The design is `templates/mail/order_shipped.html` (the struct name in
/// snake_case), where `{{ name }}` and `{{ order_id }}` are the fields. An
/// optional `order_shipped.txt` next to it is the plain-text version;
/// without one, the text is made from the HTML. Every template also gets
/// `{{ subject }}` and `{{ app_name }}` (the `APP_NAME` setting).
pub trait Mailable: Serialize {
    /// The subject line.
    fn subject(&self) -> String;

    /// The template name in `templates/mail/`, without `.html`. Defaults to
    /// the struct name in snake_case: `OrderShipped` → `order_shipped`.
    fn view(&self) -> String {
        view_name(std::any::type_name::<Self>())
    }

    /// Files to attach: `vec![Attachment::path("invoices/42.pdf")]`.
    fn attachments(&self) -> Vec<Attachment> {
        Vec::new()
    }

    /// The HTML and text bodies. Mailables render their template; override
    /// only to build the bodies in code.
    #[doc(hidden)]
    fn bodies(&self, templates: &Templates) -> Result<(Option<String>, Option<String>)> {
        let mut ctx = serde_json::to_value(self)?;
        if let Some(obj) = ctx.as_object_mut() {
            obj.entry("subject").or_insert_with(|| self.subject().into());
            obj.entry("app_name")
                .or_insert_with(|| chyabrung_core::config::env_value("APP_NAME").unwrap_or_default().into());
        }
        templates.render(&self.view(), &ctx)
    }
}

/// `my_app::mail::OrderShipped` → `order_shipped`.
fn view_name(type_name: &str) -> String {
    let base = type_name.split('<').next().unwrap_or(type_name);
    let base = base.rsplit("::").next().unwrap_or(base);
    let mut s = String::new();
    for (i, c) in base.chars().enumerate() {
        if c.is_uppercase() {
            if i > 0 {
                s.push('_');
            }
            s.extend(c.to_lowercase());
        } else {
            s.push(c);
        }
    }
    s
}

/// A one-off email written in code, without a struct or template:
///
/// ```ignore
/// Mail::to("ops@example.com").send(MailMessage::new("Disk almost full").text("Only 5% left on /data.")).await?;
/// ```
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MailMessage {
    subject: String,
    html: Option<String>,
    text: Option<String>,
    #[serde(default)]
    attachments: Vec<Attachment>,
}

impl MailMessage {
    /// A message with this subject.
    pub fn new(subject: impl Into<String>) -> Self {
        Self { subject: subject.into(), ..Self::default() }
    }
    /// An email with a design as a message, for `Notification::mail`:
    /// `MailMessage::of(OrderShippedMail { .. })`.
    pub fn of(mail: impl Mailable) -> Result<Self> {
        let (html, text) = mail.bodies(&Mailer::current()?.templates()?)?;
        Ok(Self { subject: mail.subject(), html, text, attachments: mail.attachments() })
    }
    /// The HTML body.
    pub fn html(mut self, body: impl Into<String>) -> Self {
        self.html = Some(body.into());
        self
    }
    /// The plain-text body.
    pub fn text(mut self, body: impl Into<String>) -> Self {
        self.text = Some(body.into());
        self
    }
    /// Attach a file.
    pub fn attach(mut self, attachment: Attachment) -> Self {
        self.attachments.push(attachment);
        self
    }
}

impl Mailable for MailMessage {
    fn subject(&self) -> String {
        self.subject.clone()
    }
    fn attachments(&self) -> Vec<Attachment> {
        self.attachments.clone()
    }
    fn bodies(&self, _: &Templates) -> Result<(Option<String>, Option<String>)> {
        Ok((self.html.clone(), self.text.clone()))
    }
}

/// A file attached to an email.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Attachment {
    /// The file name the recipient sees.
    pub filename: String,
    /// The MIME type, e.g. `application/pdf`.
    pub content_type: String,
    source: Source,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Source {
    #[serde(with = "as_base64")]
    Bytes(Vec<u8>),
    Path(PathBuf),
}

/// Bytes as text, so that a message can wait in a queue.
mod as_base64 {
    use base64::engine::general_purpose::STANDARD;
    use base64::Engine;
    use serde::{de::Error, Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&STANDARD.encode(bytes))
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        STANDARD.decode(String::deserialize(d)?).map_err(D::Error::custom)
    }
}

impl Attachment {
    /// A file from disk, read when the mail is sent. The name and type come
    /// from the path: `Attachment::path("storage/invoices/42.pdf")`.
    pub fn path(path: impl AsRef<Path>) -> Self {
        let path = path.as_ref();
        let filename = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
        Self { content_type: content_type_for(&filename).into(), filename, source: Source::Path(path.to_path_buf()) }
    }

    /// Bytes you already have: `Attachment::bytes("report.csv", csv.into_bytes())`.
    /// The type comes from the file name.
    pub fn bytes(filename: impl Into<String>, data: Vec<u8>) -> Self {
        let filename = filename.into();
        Self { content_type: content_type_for(&filename).into(), filename, source: Source::Bytes(data) }
    }

    /// Set the MIME type yourself.
    pub fn content_type(mut self, content_type: impl Into<String>) -> Self {
        self.content_type = content_type.into();
        self
    }

    /// The file's bytes (reading it from disk for [`Attachment::path`]).
    pub fn data(&self) -> Result<Vec<u8>> {
        match &self.source {
            Source::Bytes(b) => Ok(b.clone()),
            Source::Path(p) => std::fs::read(p)
                .map_err(|e| Error::internal(format!("Cannot attach {}: {e}", p.display()))),
        }
    }
}

fn content_type_for(filename: &str) -> &'static str {
    let ext = filename.rsplit('.').next().unwrap_or_default().to_ascii_lowercase();
    match ext.as_str() {
        "pdf" => "application/pdf",
        "csv" => "text/csv",
        "txt" => "text/plain",
        "html" | "htm" => "text/html",
        "json" => "application/json",
        "zip" => "application/zip",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "ics" => "text/calendar",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        _ => "application/octet-stream",
    }
}

// ---- sending -------------------------------------------------------------------------

/// Start an email: `Mail::to(&user.email).send(WelcomeMail { .. }).await?`.
///
/// It is sent with the app's [`Mailer`] (see [`Mailer::current`]).
pub struct Mail;

impl Mail {
    /// An email to `address` (`"ann@example.com"` or `"Ann <ann@example.com>"`).
    pub fn to(address: impl Into<String>) -> PendingMail {
        PendingMail { mailer: None, to: vec![address.into()], ..PendingMail::default() }
    }
}

/// An email with its recipients, waiting for [`send`](PendingMail::send).
#[derive(Default)]
#[must_use = "call `.send(mail).await` or `.send_later(mail)` to send it"]
pub struct PendingMail {
    mailer: Option<Mailer>,
    from: Option<String>,
    to: Vec<String>,
    cc: Vec<String>,
    bcc: Vec<String>,
    reply_to: Option<String>,
}

impl PendingMail {
    /// Another recipient.
    pub fn to(mut self, address: impl Into<String>) -> Self {
        self.to.push(address.into());
        self
    }
    /// A copy to `address`.
    pub fn cc(mut self, address: impl Into<String>) -> Self {
        self.cc.push(address.into());
        self
    }
    /// A hidden copy to `address`.
    pub fn bcc(mut self, address: impl Into<String>) -> Self {
        self.bcc.push(address.into());
        self
    }
    /// Where replies go.
    pub fn reply_to(mut self, address: impl Into<String>) -> Self {
        self.reply_to = Some(address.into());
        self
    }
    /// Another sender than `MAIL_FROM_ADDRESS`.
    pub fn from(mut self, address: impl Into<String>) -> Self {
        self.from = Some(address.into());
        self
    }

    fn prepare(self, mail: &impl Mailable) -> Result<(Mailer, Email, lettre::Message)> {
        let mailer = match self.mailer {
            Some(m) => m,
            None => Mailer::current()?,
        };
        let (html, text) = mail.bodies(&mailer.templates()?)?;
        let email = Email {
            from: self.from.unwrap_or_else(|| mailer.from.clone()),
            to: self.to,
            cc: self.cc,
            bcc: self.bcc,
            reply_to: self.reply_to,
            subject: mail.subject(),
            text: text.or_else(|| html.as_deref().map(html_to_text)),
            html,
            attachments: mail.attachments(),
        };
        // Addresses and attachments are checked before sending. Every try sends this
        // same message, so that one that arrives twice can be told by its Message-ID.
        let message = email.message()?;
        Ok((mailer, email, message))
    }

    /// Send now, and wait for the mail server to accept it.
    pub async fn send(self, mail: impl Mailable) -> Result<()> {
        let (mailer, email, message) = self.prepare(&mail)?;
        mailer.deliver(email, message).await
    }

    /// Send in the background and return at once, so the visitor doesn't
    /// wait for the mail server. A failed send is tried three times (after
    /// 1 and 5 seconds), then logged as an error. Mistakes in the mail itself
    /// (a bad address, a template error) are returned right away.
    ///
    /// Mail waiting here is lost if the app stops. For mail that must survive
    /// a restart, send it from a background job.
    pub fn send_later(self, mail: impl Mailable) -> Result<()> {
        let (mailer, email, message) = self.prepare(&mail)?;
        if !matches!(mailer.transport, Transport::Smtp(_)) {
            // `log` and `memory` never wait: tests see the mail at once.
            mailer.record(email);
            return Ok(());
        }
        tokio::spawn(async move {
            for (attempt, delay) in [1u64, 5, 0].into_iter().enumerate() {
                match mailer.deliver(email.clone(), message.clone()).await {
                    Ok(()) => return,
                    Err(e) if attempt < 2 => {
                        tracing::warn!(to = ?email.to, subject = %email.subject, "mail not sent, trying again: {}", e.message());
                        tokio::time::sleep(std::time::Duration::from_secs(delay)).await;
                    }
                    Err(e) => tracing::error!(to = ?email.to, subject = %email.subject, "mail not sent after 3 tries: {}", e.message()),
                }
            }
        });
        Ok(())
    }
}

/// A finished email, as handed to the mail server (and kept by a
/// [`Mailer::memory`] for tests).
#[derive(Debug, Clone, PartialEq)]
pub struct Email {
    /// Sender.
    pub from: String,
    /// Recipients.
    pub to: Vec<String>,
    /// Copies.
    pub cc: Vec<String>,
    /// Hidden copies.
    pub bcc: Vec<String>,
    /// Where replies go.
    pub reply_to: Option<String>,
    /// Subject line.
    pub subject: String,
    /// HTML body.
    pub html: Option<String>,
    /// Plain-text body.
    pub text: Option<String>,
    /// Attached files.
    pub attachments: Vec<Attachment>,
}

impl Email {
    fn message(&self) -> Result<lettre::Message> {
        if self.to.is_empty() {
            return Err(Error::bad_request("The email has no recipient"));
        }
        let from = mailbox(&self.from)?;
        // Mail without an id often counts as spam.
        let id = format!("<{}@{}>", chyabrung_core::str::uuid(), Some(from.email.domain()).filter(|d| d.is_ascii()).unwrap_or("localhost"));
        let mut b = lettre::Message::builder().message_id(Some(id)).from(from).subject(&self.subject);
        for t in &self.to {
            b = b.to(mailbox(t)?);
        }
        for t in &self.cc {
            b = b.cc(mailbox(t)?);
        }
        for t in &self.bcc {
            b = b.bcc(mailbox(t)?);
        }
        if let Some(r) = &self.reply_to {
            b = b.reply_to(mailbox(r)?);
        }
        let text = self.text.clone().unwrap_or_default();
        let body = match &self.html {
            Some(h) => MultiPart::alternative_plain_html(text, h.clone()),
            None => MultiPart::mixed().singlepart(SinglePart::plain(text)),
        };
        let mut mixed = MultiPart::mixed().multipart(body);
        for a in &self.attachments {
            let ct = ContentType::parse(&a.content_type).map_err(|_| {
                Error::bad_request(format!("The attachment `{}` has the content type `{}`; it must look like `application/pdf`", a.filename, a.content_type))
            })?;
            mixed = mixed.singlepart(lettre::message::Attachment::new(a.filename.clone()).body(a.data()?, ct));
        }
        b.multipart(mixed).map_err(|e| Error::internal(format!("Could not build the email: {e}")))
    }
}

/// `ann@example.com` or `Ann <ann@example.com>`. The name can have any
/// characters: `Acme, Inc. <hello@acme.test>`.
fn mailbox(address: &str) -> Result<Mailbox> {
    let wrong = match address.parse::<Mailbox>() {
        Ok(mailbox) => return Ok(mailbox),
        Err(e) => e,
    };
    let named = address.trim().strip_suffix('>').and_then(|a| a.rsplit_once('<')).and_then(|(name, email)| {
        // Two addresses, or a line break, are a mistake or a trick, not a name.
        if name.contains(|c: char| c == '<' || c == '>' || c.is_control()) {
            return None;
        }
        let name = name.trim().trim_matches('"').trim();
        Some(Mailbox::new(Some(name.to_string()).filter(|n| !n.is_empty()), email.trim().parse().ok()?))
    });
    named.ok_or_else(|| Error::bad_request(format!("Invalid email address `{address}`: {wrong}")))
}

// ---- templates -----------------------------------------------------------------------

/// Mail designs: `templates/mail/*.html` (and `*.txt`), in Jinja syntax
/// ([minijinja](https://docs.rs/minijinja)). Values are HTML-escaped in
/// `.html` files. `{% extends "layout.html" %}` shares one layout.
#[derive(Clone)]
pub struct Templates {
    env: Arc<minijinja::Environment<'static>>,
    /// Templates that failed to compile, by file name, with the error message.
    errors: Arc<std::collections::HashMap<String, String>>,
}

impl std::fmt::Debug for Templates {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<&str> = self.env.templates().map(|(n, _)| n).collect();
        f.debug_struct("Templates").field("files", &names).finish()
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

    /// Add a template under a file name, e.g. `("welcome_mail.html", "<h1>Hi {{ name }}</h1>")`.
    /// A syntax error is kept and reported when the template is used.
    pub fn add(mut self, file: &str, source: &str) -> Self {
        if let Err(e) = Arc::make_mut(&mut self.env).add_template_owned(file.to_string(), source.to_string()) {
            let msg = format!("Mail template `{file}` has an error: {e}");
            tracing::error!("{msg}");
            Arc::make_mut(&mut self.errors).insert(file.to_string(), msg);
        }
        self
    }

    /// Every `.html` and `.txt` file in `dir` (and its subfolders, named
    /// like `emails/receipt.html`).
    pub fn from_dir(dir: impl AsRef<Path>) -> Result<Self> {
        fn walk(t: &mut Templates, root: &Path, dir: &Path) -> Result<()> {
            let entries = std::fs::read_dir(dir)
                .map_err(|e| Error::internal(format!("Cannot read mail templates in {}: {e}", dir.display())))?;
            for e in entries.flatten() {
                let path = e.path();
                if path.is_dir() {
                    walk(t, root, &path)?;
                    continue;
                }
                if !matches!(path.extension().and_then(|s| s.to_str()), Some("html" | "txt")) {
                    continue;
                }
                let name = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().replace('\\', "/");
                let source = std::fs::read_to_string(&path)?;
                *t = std::mem::take(t).add(&name, &source);
            }
            Ok(())
        }
        let mut t = Self::new();
        walk(&mut t, dir.as_ref(), dir.as_ref())?;
        Ok(t)
    }

    /// Render `<view>.html` and `<view>.txt` with `ctx`: (HTML, text).
    pub fn render(&self, view: &str, ctx: impl Serialize) -> Result<(Option<String>, Option<String>)> {
        let ctx = minijinja::Value::from_serialize(&ctx);
        let render = |file: String| -> Result<Option<String>> {
            if let Some(msg) = self.errors.get(&file) {
                return Err(Error::internal(msg.clone()));
            }
            match self.env.get_template(&file) {
                Ok(t) => t.render(&ctx).map(Some).map_err(|e| Error::internal(format!("Mail template `{file}` failed: {e}"))),
                Err(_) => Ok(None),
            }
        };
        let html = render(format!("{view}.html"))?;
        let text = render(format!("{view}.txt"))?;
        if html.is_none() && text.is_none() {
            return Err(Error::internal(format!(
                "No mail template `{view}`: create {TEMPLATE_DIR}/{view}.html (`chy make:mail` does it for you)"
            )));
        }
        Ok((html, text))
    }
}

// ---- mailer -------------------------------------------------------------------------

#[derive(Clone)]
enum Transport {
    Smtp(AsyncSmtpTransport<Tokio1Executor>),
    Log,
    Memory(Arc<Mutex<Vec<Email>>>),
}

/// Where templates come from.
#[derive(Clone)]
enum TemplateSource {
    /// Read from a folder: on every send in debug builds (edit a design and
    /// send again, no restart), once in release builds.
    Dir(PathBuf, Arc<std::sync::OnceLock<Templates>>),
    /// Given in code.
    Fixed(Templates),
}

/// Sends email over SMTP, writes it to the log, or keeps it for tests.
/// Cheap to clone.
#[derive(Clone)]
pub struct Mailer {
    transport: Transport,
    from: String,
    templates: TemplateSource,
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
    /// No encryption (local catchers like Mailpit).
    None,
}

static GLOBAL_MAILER: RwLock<Option<Mailer>> = RwLock::new(None);

impl Mailer {
    fn with_transport(transport: Transport, from: &str) -> Self {
        Self {
            transport,
            from: from.into(),
            templates: TemplateSource::Dir(PathBuf::from(TEMPLATE_DIR), Arc::default()),
        }
    }

    /// An SMTP mailer.
    pub fn smtp(host: &str, port: u16, credentials: Option<(String, String)>, encryption: Encryption, from: &str) -> Result<Self> {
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
        Ok(Self::with_transport(Transport::Smtp(builder.build()), from))
    }

    /// Configure from `.env`:
    ///
    /// | value | meaning |
    /// |---|---|
    /// | `MAIL_MAILER` | `smtp` (default), `log` (write mail to the log) or `memory` (keep it, for tests) |
    /// | `MAIL_HOST`, `MAIL_PORT` | the SMTP server (port: 587, or 465 with `smtps`) |
    /// | `MAIL_SCHEME` | `smtps` for TLS on 465; `plain` for no encryption; empty for STARTTLS (plain for `127.0.0.1`/`localhost`) |
    /// | `MAIL_USERNAME`, `MAIL_PASSWORD` | login: both, or none |
    /// | `MAIL_FROM_ADDRESS`, `MAIL_FROM_NAME` | the sender |
    ///
    /// Empty values and `null` count as unset. Without `MAIL_HOST`, mail is
    /// logged instead of sent.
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
            "smtp" => {}
            other => {
                return Err(Error::internal(format!(
                    "MAIL_MAILER is `{other}`; use `smtp` (send through MAIL_HOST), `log` (write mail to the log) or `memory` (keep it, for tests)"
                )))
            }
        }
        let Some(host) = var("MAIL_HOST") else {
            tracing::warn!("MAIL_HOST is not set; mail will be logged instead of sent");
            return Ok(Self::log(&from));
        };
        let local = matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1");
        let enc = match var("MAIL_SCHEME").as_deref() {
            Some("smtps") => Encryption::Tls,
            Some("plain") => Encryption::None,
            None if local => Encryption::None,
            None | Some("smtp") => Encryption::StartTls,
            Some(other) => {
                return Err(Error::internal(format!(
                    "MAIL_SCHEME is `{other}`; use `smtps` for TLS on port 465, leave it empty for STARTTLS on 587, or use `plain` for a local mail catcher without encryption"
                )))
            }
        };
        let default_port = match enc {
            Encryption::Tls => 465,
            Encryption::StartTls => 587,
            Encryption::None => 25,
        };
        let port = match var("MAIL_PORT") {
            Some(p) => p.parse().map_err(|_| Error::internal(format!("MAIL_PORT is `{p}`; it must be a number like 587")))?,
            None => default_port,
        };
        let creds = match (var("MAIL_USERNAME"), var("MAIL_PASSWORD")) {
            (Some(u), Some(p)) => Some((u, p)),
            (None, None) => None,
            (user, _) => {
                let (set, missing) = if user.is_some() { ("MAIL_USERNAME", "MAIL_PASSWORD") } else { ("MAIL_PASSWORD", "MAIL_USERNAME") };
                return Err(Error::internal(format!("{set} is set but {missing} is not; set both to log in to the mail server, or none")));
            }
        };
        Self::smtp(&host, port, creds, enc, &from)
    }

    /// A mailer that writes each email (with its text) to the log instead of sending it.
    pub fn log(from: &str) -> Self {
        Self::with_transport(Transport::Log, from)
    }

    /// A mailer that keeps emails in memory, for tests: read them with [`Mailer::sent`].
    pub fn memory(from: &str) -> Self {
        Self::with_transport(Transport::Memory(Arc::default()), from)
    }

    /// Use these templates instead of the files in `templates/mail/`.
    pub fn templates_from(mut self, templates: Templates) -> Self {
        self.templates = TemplateSource::Fixed(templates);
        self
    }

    /// Read templates from another folder than `templates/mail/`.
    pub fn template_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.templates = TemplateSource::Dir(dir.into(), Arc::default());
        self
    }

    fn templates(&self) -> Result<Templates> {
        match &self.templates {
            TemplateSource::Fixed(t) => Ok(t.clone()),
            TemplateSource::Dir(dir, _) if !dir.is_dir() => Ok(Templates::new()),
            TemplateSource::Dir(dir, _) if cfg!(debug_assertions) => Templates::from_dir(dir),
            TemplateSource::Dir(dir, cache) => match cache.get() {
                Some(t) => Ok(t.clone()),
                None => {
                    let t = Templates::from_dir(dir)?;
                    Ok(cache.get_or_init(|| t).clone())
                }
            },
        }
    }

    /// The mailer [`Mail::to`] uses:
    ///
    /// 1. in a request, the `Mailer` registered with `App::state(mailer)`;
    /// 2. otherwise the one set with [`Mailer::set_global`];
    /// 3. otherwise one made from `.env` with [`Mailer::from_env`] (once).
    pub fn current() -> Result<Mailer> {
        if let Some(m) = chyabrung_core::extract::current_state::<Mailer>() {
            return Ok(m);
        }
        if let Some(m) = GLOBAL_MAILER.read().unwrap_or_else(|e| e.into_inner()).clone() {
            return Ok(m);
        }
        let m = Mailer::from_env()?;
        let mut g = GLOBAL_MAILER.write().unwrap_or_else(|e| e.into_inner());
        Ok(g.get_or_insert(m).clone())
    }

    /// Make this the mailer [`Mail::to`] uses outside requests (jobs, scripts).
    pub fn set_global(mailer: Mailer) {
        *GLOBAL_MAILER.write().unwrap_or_else(|e| e.into_inner()) = Some(mailer);
    }

    /// Start an email sent with this mailer: `mailer.to("ann@example.com").send(mail).await?`.
    pub fn to(&self, address: impl Into<String>) -> PendingMail {
        PendingMail { mailer: Some(self.clone()), to: vec![address.into()], ..PendingMail::default() }
    }

    /// Emails kept by a [`Mailer::memory`], oldest first.
    pub fn sent(&self) -> Vec<Email> {
        match &self.transport {
            Transport::Memory(m) => m.lock().unwrap_or_else(|p| p.into_inner()).clone(),
            _ => Vec::new(),
        }
    }

    /// Log or keep an email (the transports that never wait).
    fn record(&self, email: Email) {
        match &self.transport {
            Transport::Memory(m) => m.lock().unwrap_or_else(|p| p.into_inner()).push(email),
            _ => tracing::info!(
                to = ?email.to,
                subject = %email.subject,
                "📧 mail (MAIL_MAILER=log, not sent)\n{}",
                email.text.as_deref().unwrap_or_default()
            ),
        }
    }

    async fn deliver(&self, email: Email, message: lettre::Message) -> Result<()> {
        match &self.transport {
            Transport::Smtp(t) => {
                t.send(message)
                    .await
                    .map(|_| ())
                    .map_err(|e| Error::new(bad_gateway(), format!("The mail server did not accept the email: {e}")).with_source(e))
            }
            _ => {
                self.record(email);
                Ok(())
            }
        }
    }

    /// Check that the SMTP server answers.
    pub async fn test_connection(&self) -> Result<bool> {
        match &self.transport {
            Transport::Smtp(t) => t.test_connection().await.map_err(|e| Error::unavailable(format!("SMTP: {e}"))),
            _ => Ok(true),
        }
    }
}

fn bad_gateway() -> chyabrung_core::reexports::http::StatusCode {
    chyabrung_core::reexports::http::StatusCode::BAD_GATEWAY
}

// ---- HTML to text ---------------------------------------------------------------------

/// The plain-text version of an HTML body: paragraphs and line breaks are
/// kept, links show their address, list items get a dash, `<style>` and
/// `<script>` are dropped and entities like `&amp;` are decoded.
pub fn html_to_text(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    let mut href: Option<String> = None;
    while let Some(start) = rest.find('<') {
        out.push_str(&decode_entities(&rest[..start]));
        let Some(end) = rest[start..].find('>') else {
            rest = "";
            break;
        };
        let tag = &rest[start + 1..start + end];
        rest = &rest[start + end + 1..];
        let closing = tag.starts_with('/');
        let name: String =
            tag.trim_start_matches('/').chars().take_while(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
        match name.as_str() {
            "style" | "script" | "head" | "title" if !closing => {
                let close = format!("</{name}");
                rest = match rest.to_ascii_lowercase().find(&close) {
                    Some(i) => &rest[i..],
                    None => "",
                };
            }
            "br" => out.push('\n'),
            "p" | "div" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "tr" | "table" | "ul" | "ol" | "blockquote" | "hr" => {
                out.push_str("\n\n")
            }
            "li" if !closing => out.push_str("\n- "),
            "a" if !closing => href = attribute(tag, "href"),
            "a" => {
                if let Some(url) = href.take().filter(|u| !u.is_empty() && !u.starts_with('#')) {
                    if !out.trim_end().ends_with(url.as_str()) {
                        out.push_str(&format!(" ({url})"));
                    }
                }
            }
            _ => {}
        }
    }
    out.push_str(&decode_entities(rest));
    let mut text = String::new();
    let mut blank = false;
    for line in out.lines() {
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if line.is_empty() {
            blank = true;
            continue;
        }
        if !text.is_empty() {
            text.push_str(if blank { "\n\n" } else { "\n" });
        }
        blank = false;
        text.push_str(&line);
    }
    text
}

/// The value of `name="..."` in a tag's text.
fn attribute(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    // A space before it, so that `data-href` is not `href`.
    let found = lower.match_indices(&format!("{name}=")).find(|(i, _)| lower[..*i].ends_with(char::is_whitespace))?;
    let at = found.0 + name.len() + 1;
    let v = &tag[at..];
    let value = match v.chars().next() {
        Some(q @ ('"' | '\'')) => v[1..].split(q).next().unwrap_or_default(),
        _ => v.split_whitespace().next().unwrap_or_default(),
    };
    Some(decode_entities(value))
}

fn decode_entities(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let decoded = rest.find(';').filter(|e| *e <= 10).and_then(|end| {
            let c = match &rest[1..end] {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                "copy" => Some('\u{a9}'),
                "reg" => Some('\u{ae}'),
                "euro" => Some('\u{20ac}'),
                "hellip" => Some('\u{2026}'),
                "ndash" => Some('\u{2013}'),
                "mdash" => Some('\u{2014}'),
                "middot" => Some('\u{b7}'),
                "rarr" => Some('\u{2192}'),
                e if e.starts_with("#x") || e.starts_with("#X") => u32::from_str_radix(&e[2..], 16).ok().and_then(char::from_u32),
                e if e.starts_with('#') => e[1..].parse().ok().and_then(char::from_u32),
                _ => None,
            };
            c.map(|c| (c, end))
        });
        match decoded {
            Some((c, end)) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Serialize)]
    struct WelcomeMail {
        name: String,
    }

    impl Mailable for WelcomeMail {
        fn subject(&self) -> String {
            format!("Welcome, {}!", self.name)
        }
    }

    fn templates() -> Templates {
        Templates::new()
            .add("layout.html", "<html><body>{% block content %}{% endblock %}<p>{{ app_name }}</p></body></html>")
            .add("welcome_mail.html", "{% extends \"layout.html\" %}{% block content %}<h1>Hi {{ name }}</h1>{% endblock %}")
    }

    async fn one_from(from: &str) -> Email {
        let mailer = Mailer::memory(from);
        mailer.to("ann@example.com").send(MailMessage::new("x").text("y")).await.unwrap();
        mailer.sent().remove(0)
    }

    fn raw(email: &Email) -> String {
        String::from_utf8(email.message().unwrap().formatted()).unwrap()
    }

    #[tokio::test]
    async fn names_can_have_any_characters() {
        for name in ["Acme, Inc.", "Shop (Nepal)", "A @ B", "Shop: Nepal", "a\\b", "O'Neil & Co", "च्याब्रुङ", "Say \"Hi\""] {
            let mailer = Mailer::memory(&format!("{name} <app@example.com>"));
            let sent = mailer.to(format!("{name} <ann@example.com>")).send(MailMessage::new("x").text("y")).await;
            assert!(sent.is_ok(), "{name}: {sent:?}");
            let message = mailer.sent()[0].message().unwrap();
            assert_eq!(message.envelope().from().unwrap().to_string(), "app@example.com", "{name}");
            assert_eq!(message.envelope().to().iter().map(|a| a.to_string()).collect::<Vec<_>>(), ["ann@example.com"], "{name}");
        }
        let from = raw(&one_from("Acme, Inc. <a@b.co>").await);
        assert!(from.contains("From: =?utf-8?b?QWNtZSwgSW5jLg==?= <a@b.co>"), "{from}");
        for bad in ["Ann <a@b.co>, Bob <b@b.co>", "a@b.co, Bob <b@b.co>\r\nBcc: c@b.co", "Ann\r\nBcc: c@b.co <a@b.co>", "Ann <not an email>", "<>"] {
            assert!(mailbox(bad).is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn every_mail_has_an_id_of_the_sender() {
        let (a, b) = (raw(&one_from("App <app@shop.test>").await), raw(&one_from("App <app@shop.test>").await));
        let id = |raw: &str| raw.lines().find(|l| l.starts_with("Message-ID: <") && l.ends_with("@shop.test>")).map(str::to_string);
        assert!(id(&a).is_some() && id(&a) != id(&b), "{a}");
    }

    #[tokio::test]
    async fn a_wrong_content_type_is_an_error() {
        let file = Attachment::bytes("a.pdf", b"x".to_vec()).content_type("pdf");
        let e = Mailer::memory("a@b.co").to("c@d.co").send(MailMessage::new("x").attach(file)).await.unwrap_err();
        assert!(e.message().contains("a.pdf") && e.message().contains("application/pdf"), "{}", e.message());
    }

    #[test]
    fn view_names_follow_the_struct() {
        assert_eq!(view_name("my_app::mail::OrderShipped"), "order_shipped");
        assert_eq!(view_name("WelcomeMail"), "welcome_mail");
        assert_eq!(WelcomeMail { name: "x".into() }.view(), "welcome_mail");
    }

    #[tokio::test]
    async fn mailables_render_with_layout_and_escape() {
        let mailer = Mailer::memory("App <app@example.com>").templates_from(templates());
        mailer.to("ann@example.com").cc("boss@example.com").send(WelcomeMail { name: "<Ann>".into() }).await.unwrap();
        let sent = mailer.sent();
        assert_eq!(sent.len(), 1);
        let m = &sent[0];
        assert_eq!((m.subject.as_str(), m.from.as_str()), ("Welcome, <Ann>!", "App <app@example.com>"));
        assert_eq!((m.to.clone(), m.cc.clone()), (vec!["ann@example.com".to_string()], vec!["boss@example.com".to_string()]));
        let html = m.html.as_deref().unwrap();
        assert!(html.contains("<h1>Hi &lt;Ann&gt;</h1>") && html.starts_with("<html>"), "{html}");
        assert_eq!(m.text.as_deref().unwrap().lines().next(), Some("Hi <Ann>"));
    }

    #[tokio::test]
    async fn messages_and_attachments() {
        let mailer = Mailer::memory("app@example.com");
        let msg = MailMessage::new("Report").text("See attached.").attach(Attachment::bytes("report.csv", b"a,b".to_vec()));
        mailer.to("ann@example.com").send_later(msg).unwrap();
        let m = &mailer.sent()[0];
        assert_eq!(m.attachments[0].content_type, "text/csv");
        let raw = String::from_utf8(m.message().unwrap().formatted()).unwrap();
        assert!(raw.contains("Subject: Report") && raw.contains("report.csv"), "{raw}");
        assert_eq!(Attachment::path("files/a.PDF").content_type, "application/pdf");
        let missing = MailMessage::new("x").attach(Attachment::path("no/such/file.pdf"));
        assert!(mailer.to("a@b.co").send(missing).await.unwrap_err().message().contains("Cannot attach"));
    }

    #[tokio::test]
    async fn mistakes_are_explained() {
        let mailer = Mailer::memory("app@example.com").templates_from(Templates::new());
        let e = mailer.to("ann@example.com").send(WelcomeMail { name: "Ann".into() }).await.unwrap_err();
        assert!(e.message().contains("templates/mail/welcome_mail.html"), "{}", e.message());
        let e = mailer.to("not an email").send(MailMessage::new("x").text("y")).await.unwrap_err();
        assert!(e.message().contains("Invalid email address"), "{}", e.message());
        let broken = Templates::new().add("welcome_mail.html", "{% if x %}never closed");
        let e = mailer.templates_from(broken).to("a@b.co").send(WelcomeMail { name: "A".into() }).await.unwrap_err();
        assert!(e.message().contains("has an error"), "{}", e.message());
    }

    #[test]
    fn templates_from_dir_with_subfolders() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("layout.html"), "<main>{% block content %}{% endblock %}</main>").unwrap();
        std::fs::create_dir(d.path().join("orders")).unwrap();
        std::fs::write(d.path().join("orders/shipped.html"), "{% extends \"layout.html\" %}{% block content %}#{{ id }}{% endblock %}").unwrap();
        std::fs::write(d.path().join("orders/shipped.txt"), "Order {{ id }} shipped").unwrap();
        let t = Templates::from_dir(d.path()).unwrap();
        let (html, text) = t.render("orders/shipped", serde_json::json!({ "id": 42 })).unwrap();
        assert_eq!(html.as_deref(), Some("<main>#42</main>"));
        assert_eq!(text.as_deref(), Some("Order 42 shipped"));
    }

    #[test]
    fn html_becomes_readable_text() {
        let html = r#"<html><head><style>p { color: red }</style></head><body>
            <h1>Hi Ann &amp; Co</h1><p>Your order<br>is on its way.</p>
            <ul><li>Drum</li><li>Sticks</li></ul>
            <p><a href="https://shop.test/orders/1">Track it</a> &#8212; thanks!</p></body></html>"#;
        assert_eq!(
            html_to_text(html),
            "Hi Ann & Co\n\nYour order\nis on its way.\n\n- Drum\n- Sticks\n\nTrack it (https://shop.test/orders/1) \u{2014} thanks!"
        );
        assert_eq!(html_to_text("a &unknown; b & c"), "a &unknown; b & c");
        assert_eq!(html_to_text("&copy; 2026 Shop"), "\u{a9} 2026 Shop");
        assert_eq!(html_to_text(r#"<a data-href="/track" href="https://a.b">Open</a>"#), "Open (https://a.b)");
    }

    #[test]
    fn bad_settings_are_explained() {
        assert!(view_name("x::Y<Z>") == "y");
        let _guard = ENV.lock().unwrap();
        std::env::set_var("MAIL_MAILER", "smpt");
        let e = Mailer::from_env().unwrap_err();
        assert!(e.message().contains("MAIL_MAILER is `smpt`"), "{}", e.message());
        std::env::set_var("MAIL_MAILER", "smtp");
        std::env::set_var("MAIL_HOST", "smtp.example.com");
        std::env::set_var("MAIL_SCHEME", "tls");
        assert!(Mailer::from_env().unwrap_err().message().contains("MAIL_SCHEME is `tls`"));
        for scheme in ["plain", "smtps", "smtp", ""] {
            std::env::set_var("MAIL_SCHEME", scheme);
            assert!(Mailer::from_env().is_ok(), "{scheme}");
        }
        std::env::set_var("MAIL_USERNAME", "ann");
        assert!(Mailer::from_env().unwrap_err().message().contains("MAIL_PASSWORD is not"));
        std::env::set_var("MAIL_PASSWORD", "secret");
        assert!(Mailer::from_env().is_ok());
        std::env::remove_var("MAIL_USERNAME");
        assert!(Mailer::from_env().unwrap_err().message().contains("MAIL_USERNAME is not"));
        std::env::remove_var("MAIL_PASSWORD");
        for k in ["MAIL_MAILER", "MAIL_HOST", "MAIL_SCHEME"] {
            std::env::remove_var(k);
        }
    }

    static ENV: Mutex<()> = Mutex::new(());
}
