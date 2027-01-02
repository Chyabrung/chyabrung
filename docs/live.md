# Live pages

On a live page, buttons and inputs call Rust functions on the server. You write
no JavaScript, no API and no extra routes, and the page never reloads.

```rust
// src/live/todo_list.rs
use crate::models::Todo;
use chyabrung::prelude::*;

#[live]
#[derive(Validate)]
pub struct TodoList {
    #[validate(required, max = 200)]
    title: String,
}

#[live]
impl TodoList {
    async fn add(&mut self) -> Result<()> {
        self.validate()?;
        Todo::create(&json!({ "title": self.title })).await?;
        self.title.clear();
        Ok(())
    }

    async fn delete(&mut self, id: i64) -> Result<()> {
        Todo::find(id).await?.delete().await?;
        Ok(())
    }

    async fn render(&self) -> Result<View> {
        let todos = Todo::query().latest().get().await?;
        Ok(view("live.todo_list", data! { todos }))
    }
}
```

```html
<!-- views/live/todo_list.chy.rs -->
{% extends "layouts.app" %}

{% block content %}
    <form chy:submit="add">
        <input chy:model="title" placeholder="What needs doing?">
        <button>Add</button>
        <p>{{ error("title") }}</p>
    </form>

    {% for todo in todos %}
        <p chy:key="{{ todo.id }}">
            {{ todo.title }}
            <button chy:click="delete({{ todo.id }})" chy:confirm="Delete this todo?">Delete</button>
        </p>
    {% endfor %}
{% endblock %}
```

```rust
// src/routes/web.rs
route.live("/todos", TodoList);
```

`chy make:live TodoList` creates the first two files. Live pages need the `auth`
feature with `sessions(key)` on the app, which new apps have.

## How it works

The **fields** of the struct are the state of the page, and the view can show them:
`{{ title }}`. Every `async fn` is an **action** the view can call. After an action,
`render` runs again and only what is different changes on the page. What the user
was typing, the focus and the scroll position stay.

Load lists from the database in `render`, not into fields: the fields travel with
the page, so keep them small.

## In the view

| Write | Does |
|---|---|
| `chy:click="delete(5)"` | calls the action `delete` with `5` |
| `chy:submit="add"` | on a form: calls `add` when it is submitted |
| `chy:model="title"` | ties an input to a field; it is sent with the next action |
| `chy:model.live="search"` | the same, and sent while the user types |
| `chy:poll="5s"` | runs `render` again every 5 seconds, or `1m` for every minute, while the tab is open |
| `chy:loading` | an element that only shows while an action runs |
| `chy:loading="add"` | the same, only for the action or field `add` |
| `chy:confirm="Delete this?"` | asks first; works on every page, also on normal links and forms |
| `chy:key="{{ todo.id }}"` | says which row is which in a list that changes |
| `chy:ignore` | the page never changes this element, e.g. a map made by a script |

`chy:model` works with text, numbers, dates, checkboxes, radio buttons and
`<select>`. A checkbox gives a `bool`, or with a `Vec<String>` field the list of
the checked values. `chy:model="address.city"` ties an input to a field in a field.
For file uploads, use a normal [form](views.md#forms).

Values in brackets are numbers, `true`, `false`, `null` or text in quotes:
`move_to(5, 'done')`. For text from your data use
`chy:click='rename({{ todo.title|tojson }})'`, with single quotes around it, so
quotes in the text are safe.

```html
<button chy:click="publish">Publish</button>
<span chy:loading="publish">Publishing…</span>

<p chy:poll="10s">{{ online }} people online</p>
```

While an action runs, the element and `<html>` have a `data-loading` attribute, and
the button has `aria-busy="true"`:

```css
button[data-loading] { opacity: 0.5; }
```

A search that updates while typing needs one field and one attribute:

```html
<input chy:model.live="search" placeholder="Search…">
```

```rust
async fn render(&self) -> Result<View> {
    let todos = Todo::query().where_like("title", format!("%{}%", self.search)).get().await?;
    Ok(view("live.todo_list", data! { todos }))
}
```

## With the rest of your page

- `data-live` and `refresh()` from [Interactive pages](interactive.md) work here too: they
  run `render` again and keep what the user has typed.
- A dialog with a `chy:submit` form in it closes when the action went well, and stays
  open when a message is shown.
- Slow parts made with `.later()` are for normal pages. On a live page, show the page first
  and load the rest with an action or `chy:poll`.
- Put `chy:ignore` on an element that a script fills.

## Actions

An action returns nothing, a `Redirect`, or a `Result` of one.

- `self.validate()?` shows the messages in the view with `{{ error("title") }}`.
- Any other error is shown to the user as a short message. In production, server
  errors do not show their details.
- `Redirect::to("/todos/5")` goes to another page.

Arguments that can be read from the request are, as in a handler. The rest come
from the brackets in the view:

```rust
async fn delete(&mut self, id: i64, user: Auth<User>) -> Result<()> {
    let todo = Todo::find(id).await?;
    user.authorize(TodoPolicy::delete, &todo).await?;
    todo.delete().await?;
    Ok(())
}
```

## Starting values

Fields start empty (`""`, `0`, `false`). `mount` runs once, when the page is
opened, and can fill them:

```rust
// route.live("/todos/{id}/edit", EditTodo);
async fn mount(&mut self, Path(id): Path<i64>) -> Result<()> {
    let todo = Todo::find(id).await?;
    self.id = todo.id;
    self.title = todo.title;
    Ok(())
}
```

## Security

- **Everyone who can open the page can call every `async fn` in the `#[live]` block,
  with any values.** Check in the action what the user may do, as in a handler. A check in
  `mount` is not enough: it runs only when the page is opened, not for the buttons.
  A plain `fn` is a helper the browser cannot call.
- Middleware protects the page and its actions:
  `route.live("/todos", TodoList).middleware(require_auth())`.
- The state is encrypted. The browser cannot read it, and can only change fields the
  view has in a `chy:model`: `self.id` above stays what `mount` set. The value of
  a `chy:model` field is visible in the page.
- State belongs to one page address and one logged-in user. After logging in or
  out elsewhere, the page refreshes itself.

A user can go back to an earlier state of their page, so keep what must be exact,
such as a balance or the number of attempts, in the database.

## Testing

```rust
#[chyabrung::test]
async fn adds_a_todo() {
    let page = client().await.live("/todos").await;
    page.set("title", "Milk").call("add", ()).await.assert_see("Milk");
}
```

`call("delete", 5)` passes one value and `call("move_to", (5, "done"))` several.
`refresh()` sends what was `set` without an action. See [Testing live pages](testing-live.md), and
[browser tests](testing-browser.md) to see the page react.

## Live page or Rust script?

Use a live page when the server is involved: saving, searching, validating. Use a
[Rust script](views.md#rust-scripts) for what must react without waiting for the
server, such as a drawing or a menu. A live page can have both.
