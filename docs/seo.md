# Search engines

Pages arrive as finished HTML, so search engines can read them. To tell them, and
apps that show link previews, what a page is about, run this once in your app:

```sh
chy add seo
```

It adds `{{ seo() }}` to the `<head>` of your layout, and `src/routes/seo.rs` with
`sitemap.xml` and `robots.txt`. On your server, set the address of the site in `.env`:

```
APP_URL=https://example.com
```

## Describing a page

```rust
async fn show(post: Post) -> View {
    let (title, text, image) = (post.title.clone(), post.body.clone(), post.image.clone());
    view("posts.show", data! { post }).seo(title, text, image.as_str())
}
```

The three values are the title, the description and an image for link previews. Without
an image, write `None`. Of a long description only the first 160 letters are used.

A view without a handler does it itself:

```html
{% block title %}About{% endblock %}
{% block seo %}{{ seo(title="About", description="Shoes made by hand since 1998") }}{% endblock %}
```

The page gets a `description`, the `og:` and `twitter:card` tags, and a canonical link:
the one address search engines should show. It leaves out everything after the `?`
except the page number of a list. For another address, write `seo(canonical="/shoes")`.

The `<title>` comes from `.seo(...)` too, unless the view has its own `title` block.

## Keeping a page out

```rust
view("account", ()).noindex()
```

This only asks search engines not to list the page. To keep people out, use
[authentication](auth.md).

## The sitemap

List your pages in `src/routes/seo.rs`:

```rust
async fn sitemap() -> Result<Sitemap> {
    let mut map = Sitemap::new();
    map.add("/").add("/about");
    for post in Post::query().get().await? {
        map.add_changed(format!("/posts/{}", post.slug), post.updated_at);
    }
    Ok(map)
}
```

After you publish the site, add `https://example.com/sitemap.xml` in Google Search Console.

`robots.txt` allows every page when `APP_ENV=production`. Everywhere else it asks
search engines to stay away, so a test site is not found.

## Good to know

- Use one `<h1>` on each page, and addresses with words: `/posts/red-shoes`.
- Give every image an `alt` text.
- Put important text in the page itself. Parts from `data-load` and `data-later` need
  JavaScript to show.
