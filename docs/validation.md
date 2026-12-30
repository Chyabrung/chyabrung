# Validation

Validation checks what a user sends before your code uses it. You write the rules
above each field, and wrong input never reaches your handler.

- [Your first form](#your-first-form)
- [How rules work](#how-rules-work)
- [All rules](#all-rules)
- [Your own messages](#your-own-messages)
- [Your own rules](#your-own-rules)
- [Lists and nested types](#lists-and-nested-types)
- [Checking by hand](#checking-by-hand)
- [Common problems](#common-problems)

## Your first form

**1. Describe the input.** Each field has a type and its rules:

```rust
use chyabrung::prelude::*;

#[derive(Deserialize, Validate)]
pub struct SignUp {
    #[validate(required, min = 2, max = 50)]
    pub name: String,
    #[validate(required, email, unique("users", "email"))]
    pub email: String,
    #[validate(required, password(min = 8, numbers), confirmed)]
    pub password: String,
    pub password_confirmation: String,
    #[validate(accepted)]
    pub terms: bool,
}
```

`chy make:request SignUp --fields "name,email"` writes such a file to `src/requests/`.

**2. Take it as the last argument of the handler.** When the handler runs, every
rule has passed:

```rust
async fn sign_up(input: SignUp) -> Result<Redirect> {
    // save input.name, input.email ...
    Ok(Redirect::to("/welcome"))
}
```

**3. Show the messages in the view.** `old` puts back what the user typed:

```html
<form method="post" action="/sign-up">
    {{ csrf_field() }}

    <input name="email" value="{{ old("email") }}">
    <p>{{ error("email") }}</p>

    <input name="password" type="password">
    <input name="password_confirmation" type="password">
    <p>{{ error("password") }}</p>

    <label><input name="terms" type="checkbox"> I agree to the terms</label>
    <p>{{ error("terms") }}</p>

    <button>Sign up</button>
</form>
```

Wrong input sends the browser back to the form. This needs sessions, see
[Forms](views.md#forms).

An API client gets the same messages as JSON, with the status `422`:

```json
{"error":{"status":422,"code":"validation_failed","message":"The given data was invalid.",
  "details":{"fields":{"email":["The email field must be a valid email address."],
                       "name":["The name field must be at least 2 characters."]}}}}
```

`GET`, `HEAD` and `DELETE` requests are read from the query string. The others are
read from the body: JSON or an HTML form.

## How rules work

**Separate rules with commas.** All of them must pass:

```rust
#[validate(required, min = 3, max = 20)]
username: String,
```

**The type is a rule too.** `age: u32` only takes whole numbers from 0 up,
`starts_on: Date` only real dates, and `id: Uuid` only UUIDs. When a form sends
`abc` for the age, `error("age")` says "The age field must be a whole number."

**An empty field passes, unless you say `required`.** An empty field is `None`, a
blank text or an empty list. So this website may be left out, but when it is there,
it must be a web address:

```rust
#[validate(url)]
website: Option<String>,
```

Three kinds of rules look at blank text as well:

- `required...` and `accepted...`, which ask for a value;
- `same` and `confirmed`, which compare it with the other field;
- `min`, `length` and `size`, because a blank text has 0 characters.

**Use `Option` for fields that may be empty.** An input left blank in a form is
`None`, also for numbers and dates. Without `Option`, a missing field is reported
like a failed `required`. In a form, two types are never missing: a `bool` is
`false`, and a `Vec` is empty.

## All rules

Looking for one? Search this page for its name.

### Must be filled in

| Rule | The field must be |
|---|---|
| `required` | filled in |
| `required_if(plan, "pro")` | filled in when `plan` is `pro`; several values work too: `required_if(plan, "pro", "team")` |
| `required_unless(plan, "free")` | filled in, except when `plan` is `free` |
| `required_with(city, zip)` | filled in when `city` **or** `zip` is filled in |
| `required_with_all(city, zip)` | filled in when `city` **and** `zip` are filled in |
| `required_without(email)` | filled in when `email` is empty; with several fields, when **any** of them is empty |
| `required_without_all(email, phone)` | filled in when **all** of these are empty |
| `prohibited` | left empty |
| `prohibited_if(plan, "free")` | left empty when `plan` is `free` |

```rust
#[derive(Deserialize, Validate)]
struct Contact {
    #[validate(required_without(phone), email)]
    email: Option<String>,
    #[validate(required_without(email))]
    phone: Option<String>,
}
```

Here the user gives an email address, a phone number, or both.

Use `Option` with these rules for numbers, dates and `bool`: a plain `u32` always
has a value, so it is never empty.

### Yes and no

| Rule | The field must be |
|---|---|
| `accepted` | `true`, `1`, `on` or `yes`: a ticked "I agree" box |
| `accepted_if(kind, "member")` | the same, when `kind` is `member` |
| `declined` | `false`, `0`, `off` or `no` |

A checkbox fits a `bool`: `true` when it is ticked and `false` when it isn't. It
needs no rule unless the user must tick it.

### Comparing two fields

| Rule | The field must |
|---|---|
| `confirmed` | be the same as the field with `_confirmation` behind its name |
| `same(email)` | be the same as `email` |
| `different(old_password)` | not be the same as `old_password` |

`confirmed` on `password` needs a field `password_confirmation` in the same struct.
To compare numbers see [Numbers](#numbers), and for dates see [Dates](#dates).

### Allowed values

| Rule | The value must |
|---|---|
| `one_of("draft", "published")` | be one of these; numbers work too: `one_of(1, 2, 3)` |
| `not_one_of("admin", "root")` | be none of these |

### Text

| Rule | The text must | Passes |
|---|---|---|
| `email` | be an email address | `ann@example.com` |
| `url` | be a web address with `http://` or `https://` | `https://example.com` |
| `alpha` | have only letters, of any language | `Zoë`, `प्रकाश` |
| `alpha_num` | have only letters and digits | `Ann1` |
| `alpha_dash` | have only letters, digits, `-` and `_` | `my-post_1` |
| `ascii` | have only English letters, digits and signs | `Hello!` |
| `lowercase` | have no capital letters | `ann-1` |
| `uppercase` | have no small letters | `NPR` |
| `starts_with("+977", "+91")` | start with one of these | `+9779800000000` |
| `ends_with("@acme.com")` | end with one of these | `ann@acme.com` |
| `doesnt_start_with("www.")` | start with none of these | `example.com` |
| `doesnt_end_with(".exe")` | end with none of these | `photo.png` |
| `digits = 6` | have exactly 6 digits and nothing else | `012345` |
| `digits(min = 4, max = 6)` | have 4 to 6 digits | `1234` |
| `regex = "^[a-z]+$"` | match this pattern | `abc` |
| `not_regex = "[<>]"` | not match this pattern | `Hi there` |
| `timezone` | be a timezone | `Asia/Kathmandu` |
| `uuid` | be a UUID | `0190a5d2-7b3c-7def-8a1b-2c3d4e5f6071` |
| `ulid` | be a ULID | `01ARZ3NDEKTSV4RRFFQ69G5FAV` |
| `json` | be valid JSON | `{"a": 1}` |
| `ip`, `ipv4`, `ipv6` | be an IP address | `192.168.1.1`, `2001:db8::1` |
| `mac_address` | be a MAC address | `00:1a:2b:3c:4d:5e` |
| `hex_color` | be a color code | `#fff`, `#1a2b3c` |

Keep codes and phone numbers in a `String`: a number loses the zeros in front.

`regex` finds the pattern anywhere in the text. Put `^` in front and `$` behind it
to check the whole text.

### Length and size

These rules count something different for each type:

| Rule | Number | Text | List |
|---|---|---|---|
| `min = 2` | 2 or more | at least 2 characters | at least 2 items |
| `max = 5` | 5 or less | at most 5 characters | at most 5 items |
| `length(min = 2, max = 5)` | from 2 to 5 | 2 to 5 characters | 2 to 5 items |
| `size = 3` | exactly 3 | exactly 3 characters | exactly 3 items |

### Numbers

| Rule | The number must be |
|---|---|
| `gt(0)`, `gt(price)` | greater than 0, or than the field `price` |
| `gte(0)`, `gte(price)` | greater or the same |
| `lt(100)`, `lt(price)` | less |
| `lte(100)`, `lte(stock)` | less or the same |
| `multiple_of = 5` | 5, 10, 15 and so on; `multiple_of = 0.5` works too |
| `max_decimals = 2` | a number with 2 decimals or fewer, like `9.99` |

```rust
#[derive(Deserialize, Validate)]
struct StoreProduct {
    #[validate(gt(0), max_decimals = 2)]
    price: f64,
    #[validate(lt(price), label = "sale price")]
    sale_price: Option<f64>,
}
```

### Passwords

| Rule | The password must |
|---|---|
| `password` | have at least 8 characters |
| `password(min = 10, letters, mixed_case, numbers, symbols)` | have at least 10 characters, a letter, both a capital and a small letter, a number, and a symbol |
| `current_password` | be the password of the logged-in user |

Name only the parts you want: `password(numbers)` asks for 8 characters and a number.

```rust
#[derive(Deserialize, Validate)]
struct ChangePassword {
    #[validate(required, current_password)]
    current: String,
    #[validate(required, password(min = 10, numbers), confirmed, different(current))]
    password: String,
    password_confirmation: String,
}
```

`current_password` reads the column `password_hash` of the table `users`. For
another table, write `current_password("admins", "password")`. The route needs a
login; without one, the rule fails.

### Database

| Rule | The value must |
|---|---|
| `unique("users", "email")` | not be in this table and column yet |
| `exists("teams", "id")` | be in this table and column; for a list, every item |

```rust
#[derive(Deserialize, Validate)]
struct UpdateUser {
    #[validate(required, email, unique("users", "email", ignore(route), ignore_case))]
    email: String,
    #[validate(exists("teams", "id"))]
    team_id: i64,
}
```

When someone edits their profile without changing the email, `unique` finds their
own row. `ignore` leaves that row out:

| Option of `unique` | Does |
|---|---|
| `ignore(route)` | leaves out the record in the URL: `{user}` for the table `users`, or `{id}` |
| `ignore(route("member"))` | the same, when the parameter has another name |
| `ignore(auth)` | leaves out the logged-in user |
| `ignore_case` | treats `Ann@example.com` and `ann@example.com` as the same |

Two requests can arrive at the same moment, so also make the column `unique()` in
the [migration](migrations.md).

### Dates

Declare the field as [`Date` or `Timestamp`](time.md) and you get a real date.

| Rule | The date must be |
|---|---|
| `after(starts_on)`, `after_or_equal(starts_on)` | later than the field `starts_on` (or the same) |
| `before(ends_on)`, `before_or_equal(ends_on)` | earlier than the field `ends_on` (or the same) |
| `date_equals(starts_on)` | the same as the field `starts_on` |
| `after_today`, `today_or_after` | in the future (or today) |
| `before_today`, `today_or_before` | in the past (or today) |

```rust
#[derive(Deserialize, Validate)]
struct StoreBooking {
    #[validate(required, today_or_after, label = "arrival date")]
    starts_on: Date,
    #[validate(required, after(starts_on), label = "departure date")]
    ends_on: Date,
}
```

"Today" is the day in UTC. The rules also work on a [`BsDate`](bs-date.md), for which it
is the day in Nepal.

For a date you keep as a `String`:

| Rule | The text must be |
|---|---|
| `date` | a date like `2026-10-05` |
| `datetime` | a date and time like `2026-10-05T14:30:00Z` |
| `date_format("%d/%m/%Y")` | written exactly like this: `05/10/2026` |

Read a field with a `date_format` with `Date::strptime("%d/%m/%Y", &input.birthday)?`.

### Files

The field is an `UploadedFile`, an `Option<UploadedFile>` or a `Vec<UploadedFile>`,
and the form needs `enctype="multipart/form-data"`.

| Rule | The file must |
|---|---|
| `image` | be a JPEG, PNG, GIF, WebP, AVIF or BMP image |
| `extensions = "pdf, docx"` | be one of these kinds |
| `max_kilobytes = 2048` | be at most this big (1024 is 1 MB) |
| `min_kilobytes = 10` | be at least this big |
| `dimensions(min_width = 200, ratio = "1/1")` | be an image of this size in pixels |

`dimensions` takes `width`, `height`, `min_width`, `min_height`, `max_width`,
`max_height` and `ratio`.

```rust
#[derive(Deserialize, Validate)]
struct Application {
    #[validate(required, max_kilobytes = 2048, dimensions(min_width = 200, ratio = "1/1"))]
    photo: UploadedFile,
    #[validate(required, extensions = "pdf, docx")]
    letter: UploadedFile,
}
```

These rules look at the file's contents, not at its name. See
[File storage](storage.md#file-uploads) for saving the file.

## Your own messages

| Write | Does |
|---|---|
| `label = "arrival date"` | changes the field's name in the messages: "The arrival date field is required." |
| `message = "You must be an adult."` | replaces the message of every rule on this field |

```rust
#[validate(min = 18, message = "You must be an adult.")]
age: u32,
```

To translate the messages, or change one for the whole app, see
[Localization](localization.md#validation-messages).

## Your own rules

Write a function that takes the field and returns `Ok(())` or the message:

```rust
fn no_spaces(name: &String) -> Result<(), String> {
    if name.contains(' ') { Err("Spaces are not allowed.".into()) } else { Ok(()) }
}

#[derive(Deserialize, Validate)]
struct Rename {
    #[validate(required, custom = "no_spaces")]
    username: String,
}
```

For a function in another file, write its path: `custom = "crate::rules::no_spaces"`.

## Lists and nested types

| Rule | Does |
|---|---|
| `each(alpha_dash, max = 20)` | checks every item with these rules |
| `distinct` | refuses a list with the same item twice |
| `nested` | checks the rules of the struct inside |

```rust
#[derive(Deserialize, Validate)]
struct StorePost {
    #[validate(required, max = 5, distinct, each(alpha_dash, max = 20))]
    tags: Vec<String>,
    #[validate(nested)]
    author: Author,
    #[validate(nested)]
    links: Vec<Link>,
}

#[derive(Deserialize, Validate)]
struct Author {
    #[validate(required)]
    name: String,
}

#[derive(Deserialize, Validate)]
struct Link {
    #[validate(required, url)]
    address: String,
}
```

Outside `each`, `max = 5` counts the tags. Inside it, `max = 20` counts the
characters of a tag.

The errors say which item is wrong, counting from 0: `tags.1`, `author.name`,
`links.0.address`.

## Checking by hand

Handler arguments are checked for you. For a value you made yourself:

| Write | Checks |
|---|---|
| `validation::check(&input).await?` | every rule |
| `input.validate()?` | every rule except `unique`, `exists` and `current_password`, which need the database |

Add `use chyabrung::validation;` for the first one. `ignore(route)`, `ignore(auth)`
and `current_password` need a request, so they only work in a handler argument.

To check a [policy](authorization.md#authorizing-an-input-type) before the input is
read, add `#[validate(authorize(PostPolicy::update, route))]` to the struct.

## Common problems

**A blank text fails `min`.** A `String` left blank has 0 characters. When the field
may be empty, make it an `Option<String>`: then a blank input is `None`, and `min`
skips it.

**Only one wrong type is reported at a time.** The rules run after every field has
its type, so with `abc` in a number box the user sees that message first and the
others after fixing it. `<input type="number">` stops most of these in the browser.

**A JSON error names no field.** In JSON, a value of the wrong type (`"abc"` for a
number) is a `422` whose message says what was expected and where. A `bool` and a
`Vec` must be sent in JSON; add `#[serde(default)]` when they may be left out.

**A list has only one item.** Give the inputs the same name, `tags` or `tags[]`, and
the field the type `Vec<String>`.

**A rule does not compile.** The rule and the type don't fit, such as `gt` on a
`String`. The compiler message says what the rule needs.
