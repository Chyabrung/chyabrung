# Diagrams

See your app as a picture:

| Command | Shows |
|---|---|
| `chy diagram er` | your tables, their columns and how they belong together |
| `chy diagram routes` | your routes, their middleware, and the handlers that answer them |

## Install

Diagrams are a tool of their own, so only those who want them have them:

```sh
chy add diagram
```

You do this once per computer. It changes nothing in your app: no new dependency, no slower
build.

## The tables of your app

```sh
chy diagram er
```

This opens a page in your browser. Scroll to zoom, drag the background to look around, and type
to find a table. Click a table to see only what belongs to it.

A many-to-many relation has a table in between, so it shows as two lines: `users` `1:N`
`role_user` `N:1` `roles`.

Drag a table to put it where you want, as far as you like: its lines follow. Your browser
remembers the places, also when you run the command again after a change. **Reset layout** puts
everything back.

The diagram is made from the files in `migrations/`, your [models](models.md) and the
[plugins](plugins.md) in `plugins/`. Your app is not built, and no database is needed.

| Sign | Means |
|---|---|
| `PK` | primary key |
| `FK` | points to a row of another table |
| `UQ` | unique |
| `string?` | can be empty (`NULL`) |
| `1:N` on a line | one row on the left side, many on the right: a user has many posts. `N:1` is the same the other way around |
| `1:1` on a line | one row on each side: a user has one profile |
| a line that ends in three | many rows here point to the same row |
| a line that ends in a bar | at most one row here points to it |
| a dashed line | a [polymorphic relation](relationships.md#polymorphic-relations) |

## The routes of your app

```sh
chy diagram routes
```

The page starts with a **list** of every route: its method, path, handler, middleware and name,
grouped by address. Type to search in all of them, and click `GET` or `POST` to see only those. With the
middleware menu you can ask, for example, for the routes **without** `require_auth`.

**Diagram** shows the same as a picture, to explain your app to somebody or to save it.
Routes are on the left: everything below `/posts` is one card. An arrow goes
from each route to the controller or function that answers it. Words on the right of a route are
its own middleware. What runs for every route is in the card **Every route**, in order.

The picture works like the one of your tables. In a terminal, `chy routes` prints the list.

This asks your app, so it builds it first, like [`chy routes`](cli.md#listing-routes) does. A route answered by a
closure, by files or by the API docs has no arrow, because there is no name to show.

## Save it

Next to the picture, **Save** makes a JPEG, PNG, SVG or PDF of the whole diagram, with every table where
you put it. JPEG, PNG and PDF have light colors, for documents and printing. An SVG stays sharp at any size,
and is light or dark like the screen that shows it.

Or save it with a command, for example to keep it next to your code:

```sh
chy diagram er --out docs            # docs/er.svg and docs/er.mmd
chy diagram routes --out docs        # docs/routes.svg and docs/routes.mmd
chy diagram er --out docs/shop.svg   # a picture, for a README
chy diagram er --out docs/shop.mmd   # Mermaid text, which GitHub can draw
chy diagram er --out shop.html       # the page, to send to somebody
```

An existing file with that name is replaced. Without `--out`, the page is
`target/diagrams/er.html` or `routes.html`; `--no-open` writes it without opening the browser.

Files saved by the command have the automatic layout, not the places you dragged cards to.

## What the tables leave out

- Migrations written in SQL, and `schema.raw(...)`. Columns of those tables come from the model,
  so a table without a model is missing.
- Changes made in the database by hand. `chy doctor` compares your models with the real tables.
- Tables of a plugin from crates.io.

A relation to a model that is not in your app is left out, and the command says so.
