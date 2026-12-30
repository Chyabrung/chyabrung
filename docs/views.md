# Views

A view is a page written in HTML, in a `.chy.rs` file in the `views/` folder. A handler loads the data and
`view` puts it into the HTML:

```rust
use chyabrung::prelude::*;

async fn index() -> Result<View> {
    let posts = Post::query().latest().get().await?;
    Ok(view("posts.index", data! { posts, title: "Latest posts" }))
}
```

```html
<!-- views/posts/index.chy.rs -->
{% extends "layouts.app" %}

{% block content %}
    <h1>{{ title }}</h1>
    {% for post in posts %}
        <a href="/posts/{{ post.id }}">{{ post.title }}</a>
    {% else %}
        <p>No posts yet.</p>
    {% endfor %}
{% endblock %}
```

Views work in every app, with no feature to turn on. `chy make:view posts.index`
creates the file, and the layout when there is none.

The content is HTML, not Rust. `chy` adds a `.vscode/settings.json` that makes
VS Code color these files as HTML. In other editors, set the file type of
`views/**/*.chy.rs` to HTML.

A dot in a name is a folder: `posts.index` is `views/posts/index.chy.rs`.

## Passing data

| Write | The view gets |
|---|---|
| `data! { posts }` | `posts`, from the variable of that name |
| `data! { title: "Home", count: posts.len() }` | `title` and `count` |
| `view("home", page)` | the fields of any `#[derive(Serialize)]` struct |
| `view("about", ())` | nothing |
| `view("home", data).with("tab", "new")` | one more value |

A page without a handler needs only its route:

```rust
route.view("/about", "about");
```

## Syntax

| Write | Does |
|---|---|
| `{{ post.title }}` | shows a value, HTML-escaped |
| `{{ html\|safe }}` | shows HTML as it is; never use it on something a user typed |
| `{% if user %} … {% elif guest %} … {% else %} … {% endif %}` | a condition, with `and`, `or`, `not`, `==`, `in` |
| `{% for post in posts %} … {% else %} … {% endfor %}` | a loop; `else` shows when the list is empty |
| `loop.index`, `loop.first`, `loop.last`, `loop.length` | where the loop is |
| `{% set total = 3 %}` | a variable |
| `{# note #}` | a comment, not sent to the browser |
| `{{ name\|upper }}`, `{{ name\|default("Guest") }}`, `{{ posts\|length }}` | filters |

An `Option` that is `None` shows nothing. A value that was never passed is an
error that names the file and line, so typos are found right away:

```
views/posts/index.chy.rs:4: a value used here was not given to the view: ...

    <h1>{{ titel }}</h1>
```

The syntax is Jinja's; the [syntax guide](https://docs.rs/minijinja/latest/minijinja/syntax/index.html)
and the [list of filters](https://docs.rs/minijinja/latest/minijinja/filters/index.html) have the rest.

## Layouts and parts

A layout holds the frame of the page and leaves blocks open:

```html
<!-- views/layouts/app.chy.rs -->
<!doctype html>
<html lang="en">
<head>
    <title>{% block title %}My app{% endblock %}</title>
    <link rel="stylesheet" href="/assets/app.css">
</head>
<body>
    {% include "partials.nav" %}
    <main>{% block content %}{% endblock %}</main>
</body>
</html>
```

A view fills them after `{% extends "layouts.app" %}`. `{{ super() }}` inside a
block keeps what the layout had there.

## Components

A component is a macro. What is between `call` and `endcall` is its content:

```html
<!-- views/components.chy.rs -->
{% macro card(title) %}
    <section class="rounded border p-4">
        <h2>{{ title }}</h2>
        {{ caller() }}
    </section>
{% endmacro %}
```

```html
{% from "components" import card %}

{% call card("Orders") %}
    <p>{{ orders|length }} new</p>
{% endcall %}
```

## Forms

```html
<form method="post" action="/posts">
    {{ csrf_field() }}
    <input name="title" value="{{ old("title") }}">
    <p class="text-red-700">{{ error("title") }}</p>
    <button>Publish</button>
</form>
```

```rust
#[derive(Deserialize, Validate)]
struct NewPost {
    #[validate(required, max = 200)]
    title: String,
}

async fn store(session: Session, input: NewPost) -> Result<Redirect> {
    let post = Post::create(&json!({ "title": input.title })).await?;
    session.toast("Published!")?;
    Ok(Redirect::to(format!("/posts/{}", post.id)))
}
```

When the input is invalid, the browser goes back to the form, which shows the
messages and what was typed. For edit forms use `{{ old("title", post.title) }}`.
This needs the `auth` feature with `sessions(key)` and `csrf()` on the app.

## What every view can use

| Write | Gives |
|---|---|
| `csrf_field()`, `csrf_token()` | the hidden form input, or only the token |
| `old("title")`, `error("title")`, `has_errors()` | what a failed form had |
| `session("status")` | a flashed or stored session value |
| `auth` | who is logged in: `{% if auth %}{{ auth.id }}{% endif %}` |
| `path` | the current path: `{% if path == "/about" %}active{% endif %}` |
| `{{ t("welcome", name=user.name) }}` | a text in the visitor's language, see [Localization](localization.md) |
| `locale` | that language, like `en` |
| `theme` | `dark` or `light` when the visitor chose one |
| `seo()` | tags for search engines and link previews ([Search engines](seo.md)) |
| `page_url(2)` | the current address with another `page` |
| `image("/assets/cat.jpg", alt="A cat")` | a picture in the size each screen needs ([Images](images.md#showing)) |
| `route("posts.show", id=post.id)` | the URL of a named route |
| `react("Chart", sales=sales)` | a [React component](react.md) |
| `post.created_at\|date("%d %b %Y")` | a date in your format |
| `post.created_at\|date("%H:%M", tz="Asia/Kathmandu")` | the time in a timezone |
| `post.created_at\|for_humans` | `3 days ago` |
| `post.created_at\|compact_for_humans` | `3d ago` |
| `post.created_at\|bs_date("%-d %B %Y")` | a date in the [Nepali calendar](bs-date.md) |
| `order.total\|money("NPR")` | `Rs. 1,25,000.00`, and more for [numbers](numbers.md#in-views) |
| `data\|tojson` | JSON that is safe inside a `<script>` |

Add your own for the whole app:

```rust
App::new().views(
    Views::new("views")
        .share("site_name", "My shop")
        .filter("money", |cents: i64| format!("${}.{:02}", cents / 100, cents % 100)),
)
```

Then `{{ site_name }}` and `{{ price|money }}` work in every view. To share a
value for one request, call `chyabrung::view::share("cart_count", 3)` in a middleware.

## Live pages

`<button chy:click="delete(5)">` calls the Rust function `delete` on the server, and
the page shows the result without a reload. See [Live pages](live.md).

## React components

`{{ react("Chart", sales=sales) }}` shows a component from `views/react/`, with npm packages
and TypeScript when you want them. See [React components](react.md).

## Rust scripts

`<script lang="rust">` is Rust that runs in the browser:

```html
<button id="plus">+</button> <span id="count">0</span>

<script lang="rust">
    let mut count = 0;
    find("#plus").on_click(move || {
        count += 1;
        find("#count").set_text(count);
    });
</script>
```

It needs the browser target once: `rustup target add wasm32-unknown-unknown`.
`chy dev` compiles the scripts when they change, and `chy build` for production.
A compiler error shows the file and line of the view. A script starts when its
page is shown, also after moving there without a reload, and can use `.await` and `?`.

| Write | Does |
|---|---|
| `find("#title")`, `find_all("li")` | elements, by CSS selector |
| `.text()`, `.set_text(5)`, `.value()`, `.set_value("")` | what it shows, what a field holds |
| `.checked()`, `.attr("data-id")`, `.set_attr("href", url)` | checkboxes and attributes |
| `.show()`, `.hide()`, `.add_class("red")`, `.toggle_class("open")` | looks |
| `.on_click(\|\| …)`, `.on_input(\|text\| …)`, `.on_change(\|value\| …)`, `.on_submit(\|\| …)` | events |
| `.on("keydown", \|e\| log(e.key()))` | any other event |
| `create("li")`, `.append(&li)`, `.remove()` | adding and removing elements |
| `every(5.seconds(), refresh)`, `after(2.seconds(), \|\| …)` | timers; they stop when the user leaves the page |
| `refresh()`, `go("/posts")` | show the page with fresh data, or another page, without a reload |
| `toast("Saved!")` | a short message in the corner |
| `log(value)` | writes to the browser's console |

A value that several events use is made with `state`:

```rust
let count = state(0);
find("#plus").on_click(move || count.update(|n| *n += 1));
find("#show").on_click(move || log(count.get()));
```

### Calling your API

`get`, `post`, `put`, `patch` and `delete` send JSON and the CSRF token. In an
event, put them in `spawn`:

```rust
#[derive(Deserialize)]
struct Post { id: i64, title: String }

let posts: Vec<Post> = get("/api/posts").await?;

find("#save").on_click(|| spawn(async {
    let title = find("#title").value();
    match post::<Post>("/api/posts", &json!({ "title": title })).await {
        Ok(_) => refresh(),
        Err(e) => find("#error").set_text(e.field("title").unwrap_or(&e.message)),
    }
}));
```

`{{ }}` does not work inside a Rust script, because the script is compiled
before the page is made. Pass data through the page instead:

```html
<script type="application/json" id="posts">{{ posts|tojson }}</script>

<script lang="rust">
    let posts: Vec<Value> = find("#posts").json()?;
</script>
```

Everybody can read a script in their browser, so keep secrets on the server.
With a `Content-Security-Policy`, allow `'wasm-unsafe-eval'` in `script-src`.

## Error pages

`views/errors/404.chy.rs` is shown for a `404`, and the same goes for every other
status. `views/errors/error.chy.rs` is used for those without their own file. Both
get `status`, `message` and `details`, which holds what the error says besides its
message, such as `details.retry_after` for a `429`. Server errors never show their details in production,
and in development they keep the page with the details. API clients get JSON as usual.
See [Error handling](error-handling.md).

## Navigation without page reloads

Links and forms in a view work like in a single-page app, with nothing to set
up: a small script fetches the next page and shows it without reloading. It is
added to views that have a `<body>`.

- `data-reload` on a link, a form or anything around them does a normal page load.
  On `<body>` it turns this off for the whole page.
- Resting the mouse on a link fetches its page early, so it opens at once. Links
  whose address has a word like `logout` or `delete` are left out, and
  `data-no-prefetch` leaves out any link or area. Better still, make links that
  change something a form.
- A thin bar at the top shows that a page is loading. Its color is the CSS variable
  `--chy-progress`, and `data-no-progress` on `<html>` turns it off. The button of a
  form that is being sent gets `aria-busy="true"` and a spinner.
- `<html data-transition>` fades between pages.
- The layout stays: between two pages with the same layout, only `{% block content %}`
  is replaced. An open menu, a timer or a half-typed search in the layout goes on, and
  what the server changed there, like the active link, is updated.
- Scripts in the layout therefore run once, not for every page.
- An element with `data-keep` and an `id` that is on both pages is not replaced: a
  playing video or an open chat goes on.
- Scripts that set up elements of the content should be in `<head>` with `defer`, and run on the
  `chy:load` event of `document`. It fires after the first page and every later one.

To change only a part of a page, see [Interactive pages](interactive.md).

## Finding mistakes

`chy check` looks through all views and lists what is wrong with file and line: a
missing `{% endif %}`, an include that does not exist, a misspelled filter or route
name. See [Checking views](cli.md#checking-views).

## Development and production

While `chy dev` runs, a change to a view, a stylesheet or a file in `public/` shows at
once, without a rebuild. The page is not reloaded: only what you changed is replaced, so
typed text, open dialogs, the scroll position and what your scripts did stay. A change to
Rust code restarts the app and then updates the page the same way.

- When the page fails, the error is shown over it and goes away once it is fixed.
- Some changes reload the page: a changed script, Rust or JavaScript, a new element that one
  of your scripts looks for, and any change on a page whose list grows by itself (`data-append`
  with `data-load`). Typed text, open dialogs and the scroll position are kept.
- What the app holds in memory is lost when it restarts: keep it in the database or the cache.
- New elements get a `chy:update` event, for scripts that set up elements.
In a release build each view is read once. The `views/` and `dist/`
folders must be next to the binary: `chy deploy` and `chy docker` take care of it.

For Tailwind CSS, add `@source "../views";` to `style/app.css`.

`chy build --static` can write the pages to HTML files. Support it in `main`:

```rust
if let Some(dir) = chyabrung::ssg::export_requested() {
    let paths = ["/".to_string(), "/about".to_string()];
    chyabrung::ssg::export(&app.into_service()?, &paths, &dir).await?;
    return Ok(());
}
```
