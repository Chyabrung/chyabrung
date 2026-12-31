# From view to browser

The server makes finished HTML, so a page shows at once and search engines can read it. What
moves on the page is added in the browser, only where you ask for it.

## Four ways to make a page

| You write | It runs | Good for |
|---|---|---|
| [a view](views.md) | on the server | most pages |
| [a live page](live.md) | on the server, after a click | forms, searching, lists that change |
| [a Rust script](views.md#rust-scripts) | in the browser, as WebAssembly | menus, counters, drawing |
| [a React component](react.md) | in the browser | charts, editors, npm packages |

One page can use all four. [Choosing a frontend](frontend.md) helps you pick.

## A normal page

```text
 handler --> view("posts.index", data! { posts })
                 |
                 v
     views/posts/index.chy.rs  +  views/layouts/app.chy.rs
                 |
                 v
             finished HTML --> browser
```

The view gets only the data you give it, and a few [things every view can
use](views.md#what-every-view-can-use). Values are escaped, so a text of a visitor can't
become HTML.

Chyabrung adds one small script, `/_chy/app.js`. It opens the next page without loading
everything again, runs live pages and starts your scripts. Without JavaScript, normal links
and forms still work.

## A live page

A live page is a Rust struct on the server, but the server does not keep it. Its fields travel
with the page, encrypted, and come back with every click:

```text
 browser                                   server
    |                                         |
    |  <-- page + encrypted fields ---------  |  mount, render
    |                                         |
  click                                       |
    |  --- fields + "add" + inputs -------->  |  decrypt, run add(), render
    |                                         |
    |  <-- new page + new fields -----------  |
    |                                         |
  changes only what is different
```

So a live page needs no open connection and no memory on the server, and any of your servers
can answer the next click. It is also why its fields should be small. For updates that start
on the server, there are [live updates](interactive.md).

## Scripts and components

The compiler for the browser is `chy`, not your app:

| From | To | Address |
|---|---|---|
| `<script lang="rust">` in views | `dist/rust/` | `/_chy/rust/` |
| `views/react/*.jsx`, `*.tsx` | `dist/react/` | `/_chy/react/` |
| `style/app.css` | `public/app.css` | `/assets/app.css` |

All Rust scripts of your app become one WebAssembly file, which a browser downloads once.

## While you develop

`chy dev` starts your app and watches the folders:

```text
 you save a file
    |
    +-- views/ or public/  -->  the browser gets the change, no build
    |
    +-- src/               -->  cargo build --> restart --> the browser updates
```

It does not reload the page but changes what is different, so what you typed stays. See
[Development and production](views.md#development-and-production).

## For production

`chy build` makes:

1. the program, optimized;
2. the styles, scripts and components, as small as possible;
3. compressed copies of the files, in `dist/compressed/`.

The server needs the program, `chyabrung.toml` and the folders `views/`, `public/` and `dist/`
next to it, and `lang/` and `templates/` if you have them. It needs no Rust and no Node.js. `chy deploy` and `chy docker` put
everything in place. See [Deployment](deployment.md).
