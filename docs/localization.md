# Localization

Show your app in several languages. Each language is a file in `lang/`, named
by its code:

```sh
chy make:lang en
chy make:lang ne
```

```toml
# lang/en.toml
welcome = "Welcome, {name}!"

[cart]
empty = "Your cart is empty"
```

```toml
# lang/ne.toml
welcome = "स्वागत छ, {name}!"
```

In a view:

```html
<h1>{{ t("welcome", name=user.name) }}</h1>
<p>{{ t("cart.empty") }}</p>
```

In Rust:

```rust
let text = t!("welcome", name = user.name);
```

A text that a language does not have is shown in the fallback language. A key
that no language has is shown as it is, with a warning in the log. In
development, changes to the files show without a restart. A file with a mistake
stops the app at the start, with the file and line.

## One or many

Give a text several forms, and pass `count`:

```toml
[cart]
items = { zero = "No items", one = "One item", other = "{count} items" }
```

```html
{{ t("cart.items", count=items|length) }}
```

The forms are `zero`, `one`, `two`, `few`, `many` and `other`. Each language uses
the ones it needs: English `one` and `other`, Russian `one`, `few` and `many`,
Japanese only `other`. A missing form uses `other`. `count` is a whole number.

## Which language a visitor gets

1. the language they chose, kept in a cookie;
2. the best match for their browser;
3. `APP_LOCALE`.

```env
APP_LOCALE=en
APP_FALLBACK_LOCALE=en
```

Let visitors choose with a route:

```rust
route.get("/language/{locale}", |Path(locale): Path<String>| async move {
    Ok::<_, Error>((lang::remember(&locale)?, Redirect::to("/")))
});
```

```html
<a href="/language/ne">नेपाली</a>
```

A language you have no file for gets a `404`. In a layout, `locale` is the
current language:

```html
<html lang="{{ locale }}">
```

| Write | Does |
|---|---|
| `lang::locale()` | the current language |
| `lang::locales()` | every language of the app |
| `lang::set_locale("ne")?` | uses it for the rest of this request, e.g. in a middleware that knows the user's language |
| `lang::remember("ne")?` | the cookie for the visitor's next pages |
| `lang::with_locale("ne", async { ... }).await` | runs code in a language, also in jobs |

Jobs and mail have no visitor, so they use `APP_LOCALE` unless you say otherwise:

```rust
lang::with_locale(&user.locale, async {
    Mail::to(&user.email).send(WelcomeMail { name: user.name.clone() }).await
}).await?;
```

## Validation messages

`chy make:lang` puts every message of the [validation rules](validation.md) into
the file. Translate them, and the names of your fields:

```toml
[validation]
required = "{field} आवश्यक छ।"

[validation.fields]
email = "इमेल"
```

Your own messages can be keys:

```rust
#[validate(min = 18, message = "signup.too_young")]
age: u32,
```

## What is not translated

Dates from `|date` and `|for_humans`, the messages of other errors such as `404`,
and texts in Rust scripts stay as they are.

To use another folder, add `.lang(Lang::new("texts"))` to your `App`
(`use chyabrung::lang::Lang;`).
