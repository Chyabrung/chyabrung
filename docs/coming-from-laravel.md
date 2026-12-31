# Coming from Laravel

You will feel at home: routes, controllers, models, migrations, policies and queues work much
the same, and many methods have the same name. What is new is Rust: the code is compiled, so
mistakes show up before a visitor sees them, and the app is one program without PHP-FPM.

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

| Laravel | Chyabrung |
|---|---|
| `php artisan` | `chy` ([Commands](cli.md)) |
| `composer require` | `chy add` for features of Chyabrung, `cargo add` for other packages |
| `routes/web.php`, `routes/api.php` | `src/routes/web.rs`, `src/routes/api.rs` |
| `app/Http/Controllers` | `src/controllers/` |
| `app/Models` | `src/models/` |
| Form requests | `src/requests/` ([Validation](validation.md)) |
| API resources | `src/responses/` ([Resources](resources.md)) |
| `app/Policies` | `src/policies/` ([Authorization](authorization.md)) |
| `database/migrations` | `migrations/`, also in code ([Migrations](migrations.md)) |
| Blade, `resources/views` | `views/*.chy.rs` ([Views](views.md)) |
| Livewire | [Live pages](live.md) |
| Breeze, Fortify | `chy make:auth`, an API without pages ([Authentication](auth.md)) |
| Sanctum tokens | [API tokens](api-tokens.md) |
| Service container | `.state(value)` in `src/lib.rs`, then ask for it in a handler ([State](architecture-state.md)) |
| Service providers | the `App` in `src/lib.rs` |
| `config/*.php` | `.env` and `chyabrung.toml` ([Configuration](configuration.md)) |
| Queue worker, Horizon | [Jobs](jobs.md) |
| Scheduler with cron | [Scheduling](scheduling.md); it runs inside the app, without cron |
| Reverb, Echo | [Live updates](interactive.md) and [WebSockets](realtime.md) |
| Pest, PHPUnit | `chy test` ([Testing](testing.md)) |
| `tinker` | none; write a small test instead |

## A route and a controller

```php
Route::middleware('auth')->group(function () {
    Route::post('/posts', [PostController::class, 'store']);
});

class PostController extends Controller
{
    public function store(StorePostRequest $request)
    {
        $post = $request->user()->posts()->create($request->validated());
        return new PostResource($post);
    }

    public function show(Post $post)
    {
        return new PostResource($post);
    }
}
```

```rust
route.middleware(require_auth()).group(|route| {
    route.post("/posts", PostController::store);
});

#[controller]
impl PostController {
    async fn store(user: Auth<User>, input: PostRequest) -> Result<Resource<PostResource>> {
        let post = user.posts().create(&input).await?;
        Ok(PostResource::make(post).created())
    }

    async fn show(post: Post) -> Resource<PostResource> {
        PostResource::make(post)
    }
}
```

`post: Post` is route model binding, with a `404` when there is no such post. `input:
PostRequest` is a form request: when a rule fails, the handler does not run.

## Validation

```php
return [
    'title' => 'required|max:255',
    'email' => 'required|email|unique:users',
];
```

```rust
#[derive(Serialize, Deserialize, Validate)]
pub struct PostRequest {
    #[validate(required, max = 255)]
    pub title: String,
    #[validate(required, email, unique("users", "email"))]
    pub email: String,
}
```

## Eloquent

| Eloquent | Chyabrung |
|---|---|
| `Post::find(1)`, `findOrFail(1)` | `Post::find(1).await?`, a `404` when it is missing |
| `Post::where('published', true)->latest()->get()` | `Post::query().where_("published", true).latest().get().await?` |
| `Post::with('author')->paginate(20)` | `Post::with(&["author"]).paginate(page, 20).await?` |
| `$post->update(['title' => $t])` | `post.title = t; post.save().await?` |
| `$user->posts()->create([...])` | `user.posts().create(&json!({ ... })).await?` |
| `$fillable`, `$guarded` | `#[model(guarded = ["role"])]` |
| `$hidden` | `#[serde(skip_serializing, default)]` on the field |
| `$casts` | the type of the field ([Casts](casts.md)) |
| `SoftDeletes` | a field `deleted_at: Option<Timestamp>` |
| `User::factory()->count(5)->create()` | `User::factory().count(5).create(db).await?` |
| `DB::transaction(fn () => ...)` | [Transactions](database.md#transactions-and-locking) |

The underscore in `where_` is there because `where` is a word of Rust itself.

## What is different

- **A model is a struct.** You write down its columns. The migration does not add them for you,
  but `chy make:resource` writes both.
- **Relations are loaded when you ask.** `post.author` is empty until you load it with `with` or
  call `post.author()`. So there are no hidden queries in a loop.
- **The app keeps running** between requests. Something you store in a `static` is shared by all
  visitors.
- **After a change, Rust compiles.** `chy dev` does it on every save. Views show at once.

## New in Rust

You will meet these on the first day:

| You see | It means |
|---|---|
| `.await` | wait for the database, a file or another server. PHP always waits, Rust asks you to say so |
| `?` | on an error, stop here and send it as the answer. It replaces most `try`/`catch` |
| `Option<String>` | a `?string`: `Some("text")` or `None` |
| `let mut post` | a value that may change; without `mut` it can't |
| `&post` | "you may look at it, but it stays mine" |
| `.clone()` | a copy. When the compiler says a value was moved, this is often the quick answer |

The compiler is strict, and says what to do. In return, an app that compiles rarely has a typo,
a forgotten `null` or a wrong type left in it. You do not need lifetimes or generics to build
an app.

## Next

- [Getting started](getting-started.md), step by step
- [Helpdesk](example-app.md), a whole app to read
- [Query builder](query-builder.md), every method
- [Views](views.md), for what you do with Blade
