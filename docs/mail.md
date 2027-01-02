# Mail

Each kind of email is a struct in `src/mail/`, and its design is an HTML
file in `templates/mail/`. Send it from anywhere with one line:

```rust
Mail::to(&user.email).send(OrderShipped { name: user.name.clone(), order_id: order.id }).await?;
```

## Setup

```sh
chy add mail
```

This turns on the `mail` feature and creates what mail needs (anything that
already exists is left alone):

```
src/mail/mod.rs                your emails, one file each
templates/mail/layout.html     the frame around every email: logo, colors, footer
.env, .env.example             the MAIL_* settings
```

## Make an email

```sh
chy make:mail OrderShipped
```

creates two files:

```rust
// src/mail/order_shipped.rs
use chyabrung::prelude::*;

#[derive(Serialize)]
pub struct OrderShipped {
    pub name: String,
    pub order_id: i64,
}

impl Mailable for OrderShipped {
    fn subject(&self) -> String {
        format!("Order #{} is on its way", self.order_id)
    }
}
```

```html
<!-- templates/mail/order_shipped.html -->
{% extends "layout.html" %}

{% block content %}
<h1>Hi {{ name }}!</h1>
<p>Order #{{ order_id }} has shipped.</p>
{% endblock %}
```

The struct's fields are the template's variables. The template is found by
the struct's name: `OrderShipped` → `templates/mail/order_shipped.html`.
Every template also gets `{{ subject }}` and `{{ app_name }}` (`APP_NAME`
from `.env`).

Templates use Jinja syntax ([minijinja](https://docs.rs/minijinja)):
`{% if paid %}...{% endif %}`, `{% for item in items %}...{% endfor %}`,
`{{ price | round(2) }}`. Values are HTML-escaped, so a name like
`<script>` shows as text.

In development, template files are read again for every email: change a
design and send again, no restart. Release builds read them once.

## Send it

```rust
use crate::mail::OrderShipped;

#[controller]
impl OrderController {
    async fn ship(order: Order) -> Result<NoContent> {
        // ...
        Mail::to(&order.email).send(OrderShipped { name: order.name.clone(), order_id: order.id }).await?;
        Ok(NoContent)
    }
}
```

| | |
|---|---|
| `Mail::to(a).send(mail).await?` | send now; waits until the mail server accepts it |
| `Mail::to(a).send_later(mail)?` | send in the background and return at once; a failed send is tried 3 times |
| `.to(b)`, `.cc(c)`, `.bcc(d)` | more recipients: `Mail::to(a).cc("boss@shop.test").send(mail)` |
| `.reply_to(e)` | where replies go |
| `.from(f)` | another sender than `MAIL_FROM_ADDRESS` |

Addresses can include a name with any characters: `"Acme, Inc. <hello@acme.test>"`.

`send_later` keeps the visitor from waiting for the mail server. Mail
waiting there is lost if the app stops; for mail that must survive a
restart, send it from a [background job](jobs.md).

A mistake in the email itself, such as a bad address or a template error,
fails at once with a message that says what to fix. If the mail server
can't be reached, `send` fails with `502 Bad Gateway`.

### Plain text

A text version is made from the HTML for you (links show their address).
To write it yourself, add `templates/mail/order_shipped.txt` next to the
HTML file.

### Attachments

```rust
impl Mailable for Invoice {
    fn subject(&self) -> String {
        format!("Invoice #{}", self.number)
    }

    fn attachments(&self) -> Vec<Attachment> {
        vec![
            Attachment::path(format!("storage/invoices/{}.pdf", self.number)),
            Attachment::bytes("items.csv", self.csv.clone().into_bytes()),
        ]
    }
}
```

The type comes from the file name (`.pdf`, `.csv`, `.png`...); set it with
`.content_type("...")` if needed.

### A quick message without a struct

```rust
Mail::to("ops@shop.test").send(MailMessage::new("Disk almost full").text("Only 5% left on /data.")).await?;
```

`MailMessage` also has `.html(...)` and `.attach(...)`.

## Settings

```dotenv
MAIL_MAILER=smtp            # smtp | log | memory
MAIL_SCHEME=null            # null: STARTTLS (587) | smtps: TLS (465) | plain: no encryption
MAIL_HOST=smtp.postmarkapp.com
MAIL_PORT=587
MAIL_USERNAME=...
MAIL_PASSWORD=...
MAIL_FROM_ADDRESS="hello@shop.test"
MAIL_FROM_NAME="${APP_NAME}"
```

New projects start with `MAIL_MAILER=log`: each email, with its text, is
written to the log instead of sent. For a local mail catcher such as
Mailpit, use `MAIL_MAILER=smtp`, `MAIL_HOST=127.0.0.1` and its SMTP port
(`1025`); plain SMTP is used for `127.0.0.1` and `localhost`. When it has
another name, such as `mailpit` in Docker, add `MAIL_SCHEME=plain`. Never use
`plain` over the internet: everybody on the way can read the mail and the
password.

Set both `MAIL_USERNAME` and `MAIL_PASSWORD`, or none. Empty values
and `null` count as unset. Without `MAIL_HOST`, mail is logged. A setting
with a typo, like `MAIL_MAILER=smpt`, stops the app with a message saying
what the choices are.

`Mail::to` uses, in this order: the `Mailer` registered with
`App::new().state(mailer)`, the one set with `Mailer::set_global(mailer)`,
or one made from these settings. Inside a [job](jobs.md), send with the
job's mailer: `mailer.to(&self.email).send(mail).await`.

## Testing

Register a memory mailer and read what was sent:

```rust
let mailer = Mailer::memory("App <app@test>");
let c = TestClient::new(my_app::app(db).state(mailer.clone()));

c.post("/api/auth/register").json(&json!({ "name": "Ann", ... })).send().await.assert_ok();

let sent = mailer.sent();
assert_eq!(sent[0].to, ["ann@example.com"]);
assert_eq!(sent[0].subject, "Confirm your email");
assert!(sent[0].html.as_deref().unwrap().contains("Ann"));
```

With a memory mailer, `send_later` stores the email at once, so the test
sees it straight away.
