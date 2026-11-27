# Mail

Enable the `mail` feature.

```rust
let mailer = Mailer::from_env()?;
App::new().state(mailer)
```

```dotenv
MAIL_MAILER=smtp            # smtp | log | memory
MAIL_HOST=smtp.postmarkapp.com
MAIL_PORT=587
MAIL_USERNAME=...
MAIL_PASSWORD=...
MAIL_ENCRYPTION=starttls    # starttls (587) | tls (465) | none (local dev, e.g. Mailpit on 1025)
MAIL_FROM="Shop <hello@shop.test>"
```

If `MAIL_HOST` is unset, mail is logged instead of sent.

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
