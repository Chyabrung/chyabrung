# Coming from Django

Chyabrung also comes with everything in one box: models, migrations, forms, login, templates
and tests. The templates even look the same. What is new is Rust, and that there is no
ready-made admin site.

## Start

```sh
cargo install chyabrung-cli
chy new shop
cd shop
chy add auth
chy make:auth
chy make:resource Post --fields "title,body:text"
chy db:migrate
chy dev
```

Set `DB_USERNAME` and `DB_PASSWORD` in `.env` before `db:migrate`. The database is PostgreSQL
unless you [choose another](configuration.md#database-settings).

## Where things are

| Django | Chyabrung |
|---|---|
| `django-admin startproject` | `chy new shop` |
| `manage.py` | `chy` ([Commands](cli.md)) |
| Apps | a folder per subject, `chy make:module Orders` ([Modules](architecture-modules.md)) |
| `urls.py` | `src/routes/web.rs`, `src/routes/api.rs` ([Routing](routing.md)) |
| `views.py` | `src/controllers/`; the word *view* means a template here |
| `models.py` | `src/models/` ([Models](models.md)) |
| `makemigrations`, `migrate` | `chy make:migration`, `chy db:migrate` ([Migrations](migrations.md)) |
| Forms, DRF serializers (input) | `#[derive(Validate)]` ([Validation](validation.md)) |
| DRF serializers (output) | [API resources](resources.md) |
| Templates | `views/*.chy.rs` ([Views](views.md)) |
| `settings.py` | `.env` and `chyabrung.toml` ([Configuration](configuration.md)) |
| `django.contrib.auth` | `chy make:auth`, an API without pages ([Authentication](auth.md)) |
| `@login_required` | `.middleware(require_auth())` on the route |
| Permissions | [Policies](authorization.md) |
| Middleware | [Middleware](middleware.md) |
| Celery | [Jobs](jobs.md) and [scheduling](scheduling.md), without a separate program |
| Channels | [WebSockets](realtime.md) and [live updates](interactive.md) |
| Signals | [Hooks](models.md#hooks) of a model |
| Fixtures, factory_boy | [Seeding](seeding.md) and [factories](factories.md) |
| `TestCase`, `Client` | `chy test` and `TestClient` ([Testing](testing.md)) |
| The admin | none; write the pages you need |
| `manage.py shell` | none; write a small test instead |

## A page

```python
def show(request, pk):
    post = get_object_or_404(Post, pk=pk)
    return render(request, "posts/show.html", {"post": post})

urlpatterns = [path("posts/<int:pk>/", show, name="posts.show")]
```

```rust
async fn show(post: Post) -> View {
    view("posts.show", data! { post })
}

route.get("/posts/{post}", show).name("posts.show");
```

`post: Post` is `get_object_or_404`. The file is `views/posts/show.chy.rs`:

```html
{% extends "layouts.app" %}

{% block content %}
    <h1>{{ post.title }}</h1>
    {% for comment in post.comments %}
        <p>{{ comment.body }}</p>
    {% else %}
        <p>No comments yet.</p>
    {% endfor %}
{% endblock %}
```

Only two things differ from a Django template here: an empty list uses `{% else %}`, not
`{% empty %}`, and the CSRF field is `{{ csrf_field() }}`.

## A model and a form

```python
class Post(models.Model):
    title = models.CharField(max_length=255)
    author = models.ForeignKey(User, on_delete=models.CASCADE)
    created_at = models.DateTimeField(auto_now_add=True)

class PostForm(forms.ModelForm):
    class Meta:
        model = Post
        fields = ["title"]
```

```rust
#[model]
pub struct Post {
    pub id: i64,
    pub title: String,
    pub user_id: i64,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
    #[belongs_to]
    pub author: Option<User>,
}

#[derive(Serialize, Deserialize, Validate)]
pub struct PostRequest {
    #[validate(required, max = 255)]
    pub title: String,
}
```

A handler takes `input: PostRequest`. When a rule fails in a browser, the visitor goes back to
the form, with the messages and what they typed. There is no `if form.is_valid()`.

## Queries

| Django | Chyabrung |
|---|---|
| `Post.objects.get(pk=1)` | `Post::find(1).await?` |
| `Post.objects.filter(published=True)` | `Post::query().where_("published", true).get().await?` |
| `filter(views__gte=100)` | `.where_op("views", ">=", 100)` |
| `filter(title__icontains="drum")` | `.where_like("title", "%drum%")` |
| `Q(a=1) \| Q(b=2)` | `.where_("a", 1).or_where("b", 2)` |
| `order_by("-created_at")[:10]` | `.latest().limit(10)` |
| `select_related`, `prefetch_related` | `Post::with(&["author", "comments"])` |
| `Paginator(posts, 20)` | `.paginate(page, 20).await?` |
| `post.save()`, `post.delete()` | `post.save().await?`, `post.delete().await?` |
| `with transaction.atomic():` | [Transactions](database.md#transactions-and-locking) |

## What is different

- **Migrations are not found from your models.** `chy make:resource Post --fields "title"` writes
  the model and the migration together. Later you change both.
- **A query runs when you write `.get().await?`**, not when you first use the result.
- **`post.author` does not query the database.** It is `None` until you load it with `with`.
- **There is no WSGI or ASGI server** to add. The app is the server.

## New in Rust

You will meet these on the first day:

| You see | It means |
|---|---|
| `.await` | wait for the database, a file or another server. Like `await` in async Python, but behind the call |
| `?` | on an error, stop here and send it as the answer. It replaces most `try`/`except` |
| `Option<String>` | a text or `None`, and the compiler makes sure you check |
| `let mut post` | a value that may change; without `mut` it can't |
| `&post` | "you may look at it, but it stays mine" |
| `.clone()` | a copy. When the compiler says a value was moved, this is often the quick answer |

The compiler is strict, and says what to do. In return, an app that compiles rarely has a typo,
a forgotten `None` or a wrong type left in it. You do not need lifetimes or generics to build
an app.

## Next

- [Getting started](getting-started.md), step by step
- [Helpdesk](example-app.md), a whole app to read
- [Views](views.md), for templates, components and forms
- [Live pages](live.md), for pages that change without JavaScript
