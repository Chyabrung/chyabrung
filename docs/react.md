# React components

Write a React component, and place it in any view with one line. The page stays an HTML
view from your Rust code, and React takes the parts that need it.

```jsx
// views/react/Likes.jsx
import { useState } from "react";

export default function Likes({ count }) {
  const [likes, setLikes] = useState(count);
  return <button onClick={() => setLikes(likes + 1)}>♥ {likes}</button>;
}
```

```html
<!-- views/posts/show.chy.rs -->
<h1>{{ post.title }}</h1>
{{ react("Likes", count=post.likes) }}
```

## Set up

You need [Node.js](https://nodejs.org). In the folder of your app:

```sh
chy add react
chy dev
```

In a new app, the first page is now made with React: open `views/react/Welcome.jsx`,
change it and save. An app that already has its own first page gets a small
`Counter.jsx` to try instead.

There is nothing to configure. `chy dev` builds the components when you save, and
`chy build` makes the small files for production.

## Create a component

```sh
chy make:react Chart
```

| File | In a view |
|---|---|
| `views/react/Chart.jsx` | `{{ react("Chart") }}` |
| `views/react/charts/Sales.jsx` | `{{ react("charts/Sales") }}` |
| `views/react/Editor.tsx` | `{{ react("Editor") }}` |

The file exports the component with `export default`. A component can import others, and
each page loads only the code it uses. `chy check` finds a misspelled name.

## Pass data

Give the component values from your handler, by name. They arrive as props:

```rust
async fn dashboard() -> Result<View> {
    let sales = Sale::query().latest().limit(30).get().await?;
    Ok(view("dashboard", data! { sales }))
}
```

```html
{{ react("charts/Sales", sales=sales, title="Last 30 days") }}
```

```jsx
export default function Sales({ sales, title }) {
  return (
    <section>
      <h2>{title}</h2>
      {sales.map((sale) => <p key={sale.id}>{sale.amount}</p>)}
    </section>
  );
}
```

Text, numbers, lists and models all work. **Visitors can read every prop in the
source of the page**, so pass only what it shows. An [API resource](resources.md)
chooses the fields of a model.

## Show something while it loads

What stands between `call` and `endcall` is shown until the component starts:

```html
{% call react("Editor", text=post.body) %}
    <p>Loading the editor…</p>
{% endcall %}
```

## Save and load data

`api` calls your routes. It sends JSON and the CSRF token, and gives back the answer:

```jsx
import { useState } from "react";
import { api, refresh, toast } from "chyabrung";

export default function NewTodo() {
  const [title, setTitle] = useState("");
  const [error, setError] = useState("");

  async function save(event) {
    event.preventDefault();
    try {
      await api.post("/api/todos", { title });
      setTitle("");
      setError("");
      toast("Saved!");
      refresh();
    } catch (e) {
      setError(e.fields.title?.[0] ?? e.message);
    }
  }

  return (
    <form onSubmit={save}>
      <input value={title} onChange={(e) => setTitle(e.target.value)} />
      <button>Add</button>
      <p>{error}</p>
    </form>
  );
}
```

| Write | Does |
|---|---|
| `await api.get(url)` | loads data |
| `await api.post(url, data)`, `api.put`, `api.patch`, `api.delete(url)` | sends data; a `FormData` with files works too |
| `refresh()` | shows the page with fresh data; components keep their state and get the new props |
| `go("/posts")` | opens another page without a reload |
| `toast("Saved!")` | a short message in the corner |

When the server refuses, `api` throws an error with `message`, `status`, and in `fields`
the [validation](validation.md) messages of each field.

## Styles, images and packages

```sh
npm install recharts
```

```jsx
import { LineChart, Line } from "recharts";
import logo from "./logo.svg";
import "./chart.css";
```

- Any npm package for the browser works.
- A CSS file is loaded with the component that imports it.
- Tailwind classes work as in your views.

## TypeScript

End the file in `.tsx` instead of `.jsx`. For hints in your editor:

```sh
npm install --save-dev typescript @types/react
```

```json
// tsconfig.json
{
  "compilerOptions": {
    "jsx": "react-jsx", "module": "esnext", "moduleResolution": "bundler",
    "target": "es2022", "strict": true, "noEmit": true
  },
  "include": ["views/react"]
}
```

```ts
// views/react/modules.d.ts
declare module "chyabrung";
declare module "*.css";
declare module "*.svg";
```

The build does not check the types. Your editor does, and so does `npx tsc`.

## A whole page in React

Let a view hold one component. Your layout, login and routes work as before:

```html
{% extends "layouts.app" %}

{% block title %}Board{% endblock %}

{% block content %}
    {{ react("Board", tasks=tasks) }}
{% endblock %}
```

React draws in the browser, so its text is not in the HTML that the server sends. Keep
the title and the text that [search engines](seo.md) should find in the view.

## On a live page

React components work on [live pages](live.md) too. When an action changes a value, the
component gets it as a new prop and keeps its own state.

```html
<button chy:click="next_month">Next month</button>
{{ react("charts/Sales", sales=sales) }}
```

## React or a live page?

| You need | Live page | React |
|---|---|---|
| Forms, lists, search, saving | ✓ | |
| Works without Node.js | ✓ | |
| Charts, maps, text editors | | ✓ |
| Drag and drop, drawing, games | | ✓ |
| You already have the component | | ✓ |

For other libraries, see [Choosing a frontend](frontend.md).

## Production

`chy build` writes the components to `dist/react/`, and `chy deploy` and `chy docker`
take them along. The server itself does not need Node.js. Commit `package.json` and
`package-lock.json`; `node_modules/` stays out of Git.

After cloning the project on another computer, run `npm install` once.
