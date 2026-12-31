# Choosing a frontend

Every app starts with HTML views. Add the rest where a page needs it: all of these
work together, even on the same page.

| You want | Use | You write |
|---|---|---|
| Pages, forms, lists, a blog, a shop | [Views](views.md) | HTML |
| Search as you type, dialogs, infinite scroll | [Interactive pages](interactive.md) | HTML attributes |
| Buttons and inputs that save, check or load data | [Live pages](live.md) | Rust |
| Small effects in the browser | [Rust scripts](views.md#rust-scripts) | Rust |
| Charts, editors, drag and drop, npm packages | [React components](react.md) | React |
| Vue, Svelte or another library | [Your own scripts](#vue-svelte-and-other-libraries) | JavaScript |
| A mobile app, or a frontend in its own project | [The JSON API](#a-separate-frontend-or-mobile-app) | anything |

Not sure? Start with a view. You can change one part of it to a live page or a React
component later, and the rest of the page stays as it is.

## React

```sh
chy add react
```

```html
{{ react("Chart", sales=sales) }}
```

`chy` builds the components and updates the page while you work. See
[React components](react.md).

## Vue, Svelte and other libraries

Make an HTML element of your own that starts the library. The browser then starts it on
every page that has the element, and stops it when the visitor leaves.

```js
// public/vue-counter.js
import { createApp, ref } from "https://unpkg.com/vue@3/dist/vue.esm-browser.prod.js";

const Counter = {
  props: ["start"],
  setup(props) {
    const count = ref(Number(props.start));
    return { count };
  },
  template: `<button @click="count++">Clicked {{ count }} times</button>`,
};

customElements.define("vue-counter", class extends HTMLElement {
  connectedCallback() {
    this.app = createApp(Counter, { ...this.dataset });
    this.app.mount(this);
  }
  disconnectedCallback() {
    this.app.unmount();
  }
});
```

Load the script in the `<head>` of your layout, and use the element in any view:

```html
<script type="module" src="/assets/vue-counter.js"></script>
```

```html
<vue-counter data-start="{{ total }}"></vue-counter>
```

- Values go in as `data-` attributes. For a list, write `data-posts='{{ posts|tojson }}'`
  and read it with `JSON.parse(this.dataset.posts)`.
- On a [live page](live.md), add `chy:ignore` to the element.
- With a build tool, let it write its files to `public/`.

## A separate frontend or mobile app

A frontend in its own project talks to your app through the JSON API in
`src/routes/api.rs`:

```rust
pub fn routes(route: &mut Route) {
    route.resource("/posts", PostController);
}
```

```js
const posts = await fetch("https://api.example.com/api/posts").then((res) => res.json());
```

1. **Allow its address.** Browsers only let another website call your API when you say so:

   ```rust
   App::new().middleware(cors().allow_origin("https://app.example.com"))
   ```

   While you develop, use the address of its development server, such as
   `http://localhost:5173`. Mobile apps do not need this. See [CORS](middleware.md#cors)
   for several addresses, cookies and common errors.
2. **Log in with a token.** Your login route answers with a [JWT](auth.md#jwt), and the
   frontend sends it with every request as `Authorization: Bearer <token>`.
   The login route itself has no token yet, so leave it out of the
   [CSRF check](auth.md#csrf): `csrf().exempt("/api/login")`.
3. **Share the API docs.** `/docs` lists every route with its input and answer, and
   `/openapi.json` can generate a typed client. See [API docs](openapi.md).

`chy make:resource Post --fields "title,body:text"` makes the model, the table and all
API routes for it.
