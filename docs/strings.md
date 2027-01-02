# Strings

The prelude adds methods to every string:

```rust
use chyabrung::prelude::*;

"Hello World!".slug();                  // "hello-world"
"BlogPost".snake().plural();            // "blog_posts"
post.body.limit(120);                   // the first 120 characters, then "..."
```

Without the prelude: `use chyabrung::str::Str;`. Lengths and positions count
characters as people see them, not bytes: `"किताब".take(1)` is `कि`.

A database counts smaller parts, and `कि` has two of them. To fit a column, cut with
`text.chars().take(255).collect::<String>()`.

## Case

| Write | Gives |
|---|---|
| `"BlogPost".snake()` | `blog_post` |
| `"BlogPost".kebab()` | `blog-post` |
| `"blog_post".studly()` | `BlogPost` |
| `"blog_post".camel()` | `blogPost` |
| `"a nice title".title()` | `A Nice Title` |
| `"EmailNotificationSent".headline()` | `Email Notification Sent` |
| `"ann lee".upper_first()` | `Ann lee` |
| `"Ann".lower_first()` | `ann` |
| `"blogPost".split_upper()` | `["blog", "Post"]` |
| `"Hello World!".slug()` | `hello-world` |
| `"Hello World!".slug_with("_")` | `hello_world` |
| `"Ünïcödé".ascii()` | `Unicode` |

`slug` keeps the letters of every language: `"Café".slug()` is `café`. For
plain letters only, use `"Café".ascii().slug()`. For a slug no other row has, use
[`Post::unique_slug(title)`](models.md#unique-slugs).

## Plurals

| Write | Gives |
|---|---|
| `"category".plural()` | `categories` |
| `"child".plural()` | `children` |
| `"BlogPost".plural()` | `BlogPosts` |
| `"blog_posts".singular()` | `blog_post` |
| `"people".singular()` | `person` |

These know English. The table name of a [model](models.md) follows simpler
rules (`Person` → `persons`); set it with `#[model(table = "people")]`.

## Parts of a string

| Write | Gives |
|---|---|
| `"app/Http/Kernel".after("/")` | `Http/Kernel` |
| `"app/Http/Kernel".after_last("/")` | `Kernel` |
| `"app/Http/Kernel".before("/")` | `app` |
| `"app/Http/Kernel".before_last("/")` | `app/Http` |
| `"[a] and [b]".between("[", "]")` | `a] and [b` |
| `"[a] and [b]".between_first("[", "]")` | `a` |
| `"https://a.com".chop_start("https://")` | `a.com` |
| `"photo.png".chop_end(".png")` | `photo` |
| `"Build something".take(5)` | `Build` |

If the text to look for isn't there, you get the whole string. `between` and
`between_first` cut only at the sides they find: `"[a and b".between("[", "]")` is
`a and b`.

## Replacing

| Write | Gives |
|---|---|
| `"docs/api".start("/")` | `/docs/api` (added only if missing) |
| `"docs/api".finish("/")` | `docs/api/` (added only if missing) |
| `"the fox the dog".replace_last("the", "a")` | `the fox a dog` |
| `"Hello World".replace_start("Hello", "Bye")` | `Bye World` |
| `"Hello World".replace_end("World", "Ann")` | `Hello Ann` |
| `"Tacos are great".swap(&[("Tacos", "Burritos"), ("great", "fantastic")])` | `Burritos are fantastic` |

Rust's own `replace` replaces every match, and `replacen(from, to, 1)` the first one.

## Shortening

| Write | Gives |
|---|---|
| `"The quick brown fox".limit(9)` | `The quick...` |
| `"The quick brown fox".limit_with(9, " →")` | `The quick →` |
| `"The quick brown fox".words(2)` | `The quick...` |
| `"The quick brown fox".words_with(2, " >")` | `The quick >` |
| `"This is my name".excerpt("my", 3)` | `Some("...is my na...")`, or `None` if it isn't there |
| `"The quick brown fox".word_wrap(10)` | `The quick` and `brown fox` on two lines |
| `"Hello   world".word_count()` | `2` |

## Filling, hiding and cleaning

| Write | Gives |
|---|---|
| `"42".pad_start(5, '0')` | `00042` |
| `"James".pad_end(8, '-')` | `James---` |
| `"James".pad_both(10, '_')` | `__James___` |
| `"ann@example.com".mask('*', 3..)` | `ann************` |
| `"4242424242424242".mask('*', ..12)` | `************4242` |
| `"  too   many  spaces ".squish()` | `too many spaces` |
| `"/docs//api".deduplicate('/')` | `/docs/api` |
| `"(555) 123-4567".digits()` | `5551234567` |

## Matching

`*` stands for anything, and the whole string has to fit:

```rust
"posts/1/edit".resembles("posts/*");    // true
"posts".resembles("posts/*");           // false
```

## Random strings and ids

```rust
use chyabrung::str;

str::random(40);                        // letters and digits, safe as a secret token
str::password(16);                      // letters, digits and symbols
str::uuid();                            // a random UUID
str::uuid7();                           // a UUID that sorts by time
str::ulid();                            // 01K7XRWX0E4CMFRGZ8F5T0XFJN, sorts by time
```

The ids have the types `str::Uuid` and `str::Ulid`. Both work as fields of
models and requests, in queries and as route parameters. Use
`table.uuid("code")` for a UUID and `table.string("ticket")` for a ULID.
