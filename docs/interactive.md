# Interactive pages

Add an attribute to your HTML, and a link or form changes a part of the page
instead of all of it. There is no JavaScript to write, and your handlers stay
the same: they answer with a page, and the browser takes the part it needs.

## Changing a part of a page

`data-update` says which element to replace, by CSS selector:

```html
<div id="comments">
    {% for comment in comments %}<p>{{ comment.body }}</p>{% endfor %}

    <form method="post" action="/comments" data-update="#comments">
        {{ csrf_field() }}
        <input name="body" value="{{ old("body") }}">
        <p>{{ error("body") }}</p>
        <button>Send</button>
    </form>
</div>
```

The handler saves the comment and redirects to the page, as usual. Only
`#comments` changes; the rest of the page keeps its scroll position and state.

- Several elements: `data-update="#comments, #count"`.
- On an area, it counts for every link in it: `<nav data-update="#posts">`.
- A link also changes the address, so reloading and the back button work.
- A form outside of the element is emptied after it was sent, and shows its messages
  when the input is wrong. A `<dialog>` around it closes when all is well.
- When the answer does not have the element, e.g. a login page, the whole page is shown.
- A handler can also answer with only the part: a view without a `<body>`.

A Rust script inside the element runs again with the new content, so keep a script
next to the elements it uses, and timers (`every`) outside.

## Search as you type

```html
<input type="search" name="q" value="{{ q }}" data-search="#posts">
<div id="posts">…</div>
```

```rust
#[derive(Deserialize)]
struct Search { #[serde(default)] q: String }

async fn index(Query(search): Query<Search>) -> Result<View> {
    let q = search.q;
    let posts = Post::query().where_like("title", format!("%{q}%")).get().await?;
    Ok(view("posts.index", data! { posts, q }))
}
```

It works on `<select>` and checkboxes too. Inside a `method="get"` form, all fields
of the form are sent.

## Infinite scroll

```html
<ul id="posts">{% for post in posts.data %}<li>{{ post.title }}</li>{% endfor %}</ul>

{% if posts.current_page < posts.last_page %}
    <a href="{{ page_url(posts.current_page + 1) }}" data-append="#posts" data-load>Load more</a>
{% endif %}
```

`data-append` adds the items of the next page to the list, and the link becomes the
link of that page. With `data-load` it happens when the link scrolls into view;
without it, on a click. `posts` comes from `Post::query().paginate(page, 20)`.

## Slow parts

Show the page at once and fetch the slow part after it:

```html
<div data-load="/dashboard/stats">Loading…</div>
```

`/dashboard/stats` answers with a view without a `<body>`, which takes the place of
the element when it scrolls into view. The addresses in `data-load` and `data-live` are
always of your own site; those of another site are not opened.

When the part is always needed, send it in the same answer instead, with no second
route:

```html
<!-- views/dashboard.chy.rs -->
<h1>Dashboard</h1>
<div data-later="stats">Loading…</div>
```

```rust
async fn dashboard() -> View {
    view("dashboard", ()).later("stats", async {
        let stats = slow_report().await?;
        Ok(view("dashboard.stats", data! { stats }))
    })
}
```

The visitor sees the page at once, and `views/dashboard/stats.chy.rs` takes the place
of the element when it is ready. Several parts run at the same time.

- When a part fails, its element stays and gets the attribute `data-failed-load`. In
  development it shows the error.
- The page is already on its way, so a part cannot redirect, set cookies or change the session.
- Without JavaScript the visitor keeps seeing "Loading…".

## Live updates

Every open browser can follow what happens on the server:

```html
<ul id="orders" data-live="/live/orders">
    {% for order in orders %}<li>{{ order.title }}</li>{% endfor %}
</ul>
```

```rust
route.get("/live/orders", || async { live::listen("orders") });

async fn store(input: NewOrder) -> Result<Redirect> {
    Order::create(&json!({ "title": input.title })).await?;
    live::refresh("orders");
    Ok(Redirect::to("/orders"))
}
```

`live::refresh` makes each browser fetch its own page again and change only that
element, so everybody sees what they are allowed to see.

| Write | Does |
|---|---|
| `live::refresh("orders")` | the element is fetched again; it needs an `id` |
| `live::append("orders", view("orders.row", data! { order }))?` | adds HTML to its end |
| `live::prepend(…)?`, `live::replace(…)?` | adds to its start, or replaces its content |
| `live::toast("orders", "New order")` | shows a short message |

Everybody who listens gets the HTML of `append`, `prepend` and `replace`, so put
nothing private in it. Protect a private stream like any other route, e.g. with
`require_auth()`.

### Several servers

With several servers, or a queue worker that runs on its own, set one line in
`.env`. The code stays the same:

```env
LIVE_CONNECTION=redis
```

| `LIVE_CONNECTION` | Uses |
|---|---|
| not set | nothing: each server reaches only its own visitors |
| `redis` | the server of `REDIS_URL`; needs `chy add redis` |
| `pgsql` | the app's PostgreSQL database, with two more connections per server |

All servers need the same `CACHE_PREFIX` (or `APP_NAME`) with Redis, and the same
database with `pgsql`. PostgreSQL must be reached directly, or through a pooler in
session mode: transaction mode does not pass notifications on.

When the connection breaks, the app logs it, connects again, and lets every page
fetch its elements again, so nothing that was missed stays hidden.

### Without a stream

To fetch a part again every few seconds, `chy:poll` is enough. The element needs an `id`:

```html
<p id="visitors" chy:poll="10s">{{ online }} people online</p>
```

Write seconds or minutes: `5s`, `1m`. It waits while the tab is hidden. For buttons and
inputs that call Rust, see [Live pages](live.md).

## Toasts

```rust
session.toast("Saved!")?;
session.toast_error("The card was declined")?;
```

The next page shows the message in the corner, with nothing to add to your layout.
Style them with `#chy-toasts > [data-toast]`. In a Rust script, use `toast("Saved!")`.

## Components

`chy add ui` puts components into `views/components/ui.chy.rs`; new
apps have them. The file is yours: change it as you like. The
components are styled with Tailwind CSS.

```html
{% import "components.ui" as ui %}

{{ ui.button("New post", open="#new-post") }}

{% call ui.modal("new-post", "New post") %}
    <form method="post" action="/posts" data-update="#posts" class="space-y-4">
        {{ csrf_field() }}
        {{ ui.field("title", "Title") }}
        {{ ui.textarea("body", "Text") }}
        {{ ui.button("Publish") }}
    </form>
{% endcall %}
```

| Component | |
|---|---|
| `button(label, look, open)`, `link_button(label, href, look)` | looks: `primary`, `secondary`, `danger`, `ghost` |
| `field(name, label, type, value)`, `textarea(name, label, value)`, `select(name, label, options, value)` | with typed values and messages |
| `search(target)`, `pagination(page, update)`, `load_more(page, target)` | for lists |
| `modal(id, title)`, `dropdown(label)`, `card(title)`, `table(headings)` | with `call` … `endcall` |
| `menu_link(label, href)`, `tabs([["#one", "One"], …])` | for menus and tabs |
| `badge(label, color)`, `alert(message, color)`, `skeleton(lines)`, `theme_toggle()` | |

What they do comes from attributes you can use in your own HTML: `data-open="#id"` and
`data-close` for a `<dialog>`, `data-menu` on `<details>`, `data-tabs` with `data-tab="#id"`.

## Dark mode

`chy add ui` sets up Tailwind's `dark:` classes: `class="bg-white dark:bg-stone-900"`.
They follow the visitor's system until a button with `data-theme-toggle` is used. The
choice is a cookie, and `<html data-theme="{{ theme }}">` in the layout uses it, so a
dark page never flashes white.

## Images

Turn it on with `chy add images`, then:

```html
{{ image("/assets/cat.jpg", alt="A cat", width=400) }}
```

Phones get a small file and large screens a sharp one. Images load when they come into
view, and the page does not jump. The smaller files are made on the first request and
kept in `storage/cache/images`.

- The file must be in a folder served with `.static_files(…)`, or on a
  [public disk](storage.md#disks). JPEG, PNG and WebP get
  several sizes; other files are shown as they are.
- `alt` is needed: it is read to people who cannot see the image. Use `alt=""` for decoration.
- `class`, `sizes` and `eager=true` (for the image at the top of the page) are optional.

For pictures that people upload, see [Images](images.md).

## Installable apps

`chy add pwa` adds `public/manifest.webmanifest`, an icon and `views/offline.chy.rs`,
and links them in your layout. Phones and computers can then install the app, and
show the offline page when there is no connection. Put your own icon in
`public/icon.svg`. Browsers need HTTPS for this, except on `localhost`.
