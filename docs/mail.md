# Mail

Enable the `mail` feature.

```rust
let mailer = Mailer::from_env()?;
App::new().state(mailer)
```

```dotenv
MAIL_MAILER=smtp            # smtp | log | memory
MAIL_SCHEME=null            # null: STARTTLS (587) | smtps: TLS (465)
MAIL_HOST=smtp.postmarkapp.com
MAIL_PORT=587
MAIL_USERNAME=...
MAIL_PASSWORD=...
MAIL_FROM_ADDRESS="hello@shop.test"
MAIL_FROM_NAME="${APP_NAME}"
```

New projects start with `MAIL_MAILER=log` (messages go to the log). For a
local mail catcher such as Mailpit, use `MAIL_MAILER=smtp` with
`MAIL_HOST=127.0.0.1` and its SMTP port (`1025`); plain SMTP is used for
`127.0.0.1` and `localhost`. `MAIL_ENCRYPTION=starttls|tls|none` and
`MAIL_FROM="Shop <hello@shop.test>"` are also accepted. Empty values and
`null` count as unset. If `MAIL_HOST` is unset, mail is logged instead of sent.

## Sending

```rust
mailer.send(
    Mail::new()
        .to("ann@example.com")
        .cc("ops@example.com")
        .reply_to("support@example.com")
        .subject("Your receipt")
        .html("<h1>Thanks!</h1>")
        .text("Thanks!")                                        // optional; derived from HTML if missing
        .attach("receipt.pdf", "application/pdf", pdf_bytes),
).await?;
```

## Templates

Templates use Jinja syntax ([minijinja](https://docs.rs/minijinja)). Values
are HTML-escaped in `.html` templates.

```rust
let templates = Templates::new()
    .add("welcome", "Welcome, {{ name }}!", "<h1>Hi {{ name }}</h1><a href=\"{{ url }}\">Open</a>")
    .add_text("welcome", "Hi {{ name }}, open {{ url }}");

// or from files: templates/mail/welcome.html, whose first line may be "Subject: ..."
let templates = Templates::from_dir("templates/mail")?;

let mail = Mail::new().to(&user.email).template(&templates, "welcome", json!({ "name": user.name, "url": url }))?;
mailer.send(mail).await?;
```

Send mail from a [background job](jobs.md) so slow SMTP servers never delay responses.

## Testing

```rust
let mailer = Mailer::memory("App <app@test>");
// ... run the code under test ...
assert_eq!(mailer.sent()[0].subject, "Welcome, Ann!");
```
