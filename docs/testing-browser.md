# Browser tests

Some things only happen in a browser: scripts, live pages, menus, a form as a visitor fills
it in. `client.visit(path)` opens your app in a real one and controls it from Rust.

```rust
use chyabrung::prelude::*;
use chyabrung_testing::TestClient;

#[chyabrung::test]
async fn logging_in() {
    let c = TestClient::new(app());

    let page = c.visit("/login").await;
    page.fill("Email", "ann@example.com").await;
    page.fill("Password", "secret").await;
    page.click("Log in").await;

    page.assert_path("/dashboard").await;
    page.assert_see("Welcome, Ann").await;
}
```

You need Chrome, Edge or Chromium on your computer, and nothing else: no Node.js, no
drivers. The browser runs without a window. If it is in an unusual place, set `CHROME_PATH`.

If your views use [Rust scripts](views.md#rust-scripts), [React](react.md) or other files that
are built, run `chy build --scripts` first, so that the browser gets the newest ones.

## It waits for you

Never add a `sleep`. `click` waits until the button is there and can be clicked,
`assert_see` until the text is there, and `assert_dont_see` until it is gone. After 5 seconds
the test fails.

## What you can do

| Call | Does |
|---|---|
| `click("Save")` | clicks the button, link or other thing with this text |
| `fill("Email", "ann@example.com")` | types in a field, in place of what was there |
| `check("I agree")`, `uncheck("News")` | turns a checkbox on or off |
| `select("Colour", "Blue")` | chooses from a list or radio buttons |
| `attach("Photo", TestFile::image("me.png"))` | chooses a file |
| `press("Enter")` | presses a key: also `Escape`, `Tab`, `ArrowDown` ... |
| `visit("/posts")` | opens another page in the same browser |
| `resize(390, 844)` | makes the window as small as a phone |
| `screenshot("home.png")` | saves a picture |
| `run::<u32>("document.images.length")` | runs JavaScript and gives the result |
| `text()` | the text on the page |

A field is found by its label, `name`, `id` or placeholder. Both fields and what you click can
also be a CSS selector: `click("#menu")`.

Questions of the page (`confirm`) are answered with yes.

## What you can check

| Call | Checks |
|---|---|
| `assert_see("Saved")` | the page shows this text |
| `assert_dont_see("Error")` | it does not |
| `assert_path("/posts")` | the address |
| `assert_value("Title", "Hello")` | what is in a field |
| `assert_no_errors()` | no script failed |
| `assert_accessible()` | [everybody can use the page](#accessibility) |

The text is what a visitor sees: with `text-transform: uppercase`, "Save" is "SAVE".

## When a test fails

The message says which line of your test it was and what was on the page, and names a
picture of it:

```text
tests/login.rs:14:10: can't click "Log in": "Log in" is disabled
A picture of the page: target/test-screenshots/logging_in.png
```

## Already logged in

The browser gets the cookies of the client. So log in once with a quick request, and open the
page you want to test:

```rust
c.post("/login").json(&json!({ "email": "ann@example.com", "password": "secret" })).send().await;

let page = c.visit("/dashboard").await;
```

## Two visitors

Every `c.visit(..)` starts a browser of its own. Test a chat, or a live update:

```rust
let ann = c.visit("/chat").await;
let ben = c.visit("/chat").await;

ann.fill("Message", "Hi Ben").await.press("Enter").await;
ben.assert_see("Hi Ben").await;
```

## Accessibility

`assert_accessible()` finds common mistakes that lock people out, such as those who use a
screen reader:

- pictures without `alt`;
- fields without a label;
- links and buttons without a name;
- a page without a title or a language;
- an `id` that is used twice.

It can't find everything, so also try your pages with only the keyboard.

## Good to know

- [Fakes and `travel`](testing-fakes.md) work: they change your app, but not the clock
  *inside* the browser.
- A browser test takes seconds, a [request](testing-requests.md) milliseconds. Test details
  with requests, and the few most important ways through your app with a browser.
- Is your computer too busy? Run fewer at once: `chy test -- --test-threads=4`.
- GitHub's Linux, macOS and Windows machines have Chrome installed. In a container, install
  `chromium`.
- Firefox and Safari are not supported. Use a tool such as Playwright for those.
