# Coming from ASP.NET Core

A fast, typed, compiled framework is nothing new to you. Controllers, model binding, EF-like
models, policies and background work all have a counterpart, and handlers feel close to minimal
APIs.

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

| ASP.NET Core | Chyabrung |
|---|---|
| `dotnet new`, `dotnet watch` | `chy new`, `chy dev` |
| NuGet | `chy add` for features of Chyabrung, `cargo add` for other packages |
| `Program.cs` | the `App` in `src/lib.rs` |
| `[ApiController]`, `[HttpGet]` | `#[controller]`, with the URLs in `src/routes/api.rs` ([Routing](routing.md)) |
| Minimal APIs | `route.get("/hello", hello)` |
| Model binding, `[FromBody]`, `[FromQuery]` | the arguments of a handler ([Extractors](extractors.md)) |
| Data annotations, FluentValidation | `#[derive(Validate)]` ([Validation](validation.md)) |
| `DbContext`, `DbSet<Post>` | `#[model]` on a struct ([Models](models.md)) |
| `dotnet ef migrations` | [Migrations](migrations.md), which you write yourself |
| `builder.Services.AddSingleton` | `.state(value)` ([State](architecture-state.md)) |
| Middleware pipeline | [Middleware](middleware.md) |
| ASP.NET Core Identity | `chy make:auth`, an API without pages ([Authentication](auth.md)) |
| `[Authorize(Roles = "admin")]` | `require_role("admin")` on the route |
| Authorization handlers | [Policies](authorization.md) |
| `ProblemDetails`, exception handler | return an `Error` ([Error handling](error-handling.md)) |
| `appsettings.json`, user secrets | `chyabrung.toml` and `.env` ([Configuration](configuration.md)) |
| `BackgroundService`, Hangfire | [Scheduling](scheduling.md) and [jobs](jobs.md) |
| SignalR | [WebSockets](realtime.md) and [live updates](interactive.md) |
| Blazor Server | [Live pages](live.md) |
| Razor views | [Views](views.md) |
| `IHttpClientFactory` | [HTTP client](http-client.md) |
| `ILogger` | `tracing::info!` ([Logging](configuration.md#logging-and-tracing)) |
| xUnit, `WebApplicationFactory` | `chy test` and `TestClient` ([Testing](testing.md)) |

## A controller

```csharp
[ApiController]
[Route("posts")]
public class PostsController(ShopContext db) : ControllerBase
{
    [HttpGet("{id}")]
    public async Task<ActionResult<Post>> Show(long id)
    {
        var post = await db.Posts.FindAsync(id);
        return post is null ? NotFound() : post;
    }

    [HttpPost]
    [Authorize]
    public async Task<ActionResult<Post>> Store(PostRequest input)
    {
        var post = new Post { Title = input.Title };
        db.Posts.Add(post);
        await db.SaveChangesAsync();
        return Created($"/posts/{post.Id}", post);
    }
}
```

```rust
// src/routes/api.rs
route.get("/posts/{post}", PostController::show);
route.post("/posts", PostController::store).middleware(require_auth());

// src/controllers/post_controller.rs
#[controller]
impl PostController {
    async fn show(post: Post) -> Post {
        post
    }

    async fn store(input: PostRequest) -> Result<Created<Post>> {
        Ok(Created(Post::create(&input).await?))
    }
}
```

`post: Post` reads the row from the URL and answers `404` when it is missing. The database is
found by itself, so there is no context to pass around.

## A request type

```csharp
public record PostRequest(
    [Required, MaxLength(255)] string Title,
    [EmailAddress] string? Contact);
```

```rust
#[derive(Serialize, Deserialize, Validate)]
pub struct PostRequest {
    #[validate(required, max = 255)]
    pub title: String,
    #[validate(email)]
    pub contact: Option<String>,
}
```

## Queries

| EF Core | Chyabrung |
|---|---|
| `await db.Posts.FindAsync(id)` | `Post::find(id).await?`, a `404` when it is missing |
| `db.Posts.Where(p => p.Published).ToListAsync()` | `Post::query().where_("published", true).get().await?` |
| `.OrderByDescending(p => p.CreatedAt).Take(10)` | `.latest().limit(10)` |
| `.Include(p => p.Author)` | `Post::with(&["author"])` |
| `.Skip(20).Take(20)` and a count | `.paginate(2, 20).await?` |
| `SaveChangesAsync()` | `post.save().await?`, one record at a time |
| `BeginTransactionAsync()` | [Transactions](database.md#transactions-and-locking) |
| LINQ on a list | iterators ([Collections](collections.md)) |

## What is different

- **Column names are text** in a query, so a typo there shows when it runs, not when it compiles.
  A test finds it.
- **There is no change tracker.** Only `save`, `create`, `update` and `delete` write something.
- **Migrations are not made from the model.** `chy make:resource` and `chy make:model -m` write
  both for you once; after that you change both.
- **There are no exceptions.** A function that can fail returns a `Result`, and you can see it.
- **There is no garbage collector.** Memory is freed when a value goes out of scope, like a
  `using` around everything.

## New in Rust

You will meet these on the first day:

| You see | It means |
|---|---|
| `.await` | the same as in C#, written behind the call |
| `?` | on an error, stop here and send it as the answer. (It is not the `?.` of C#) |
| `Option<String>` | `string?`, and the compiler makes sure you check |
| `let mut post` | a value that may change; without `mut` it can't |
| `&post` | "you may look at it, but it stays mine" |
| `.clone()` | a copy. When the compiler says a value was moved, this is often the quick answer |

The compiler is strict, and says what to do. In return, an app that compiles rarely has a typo,
a forgotten `null` or a wrong type left in it. You do not need lifetimes or generics to build
an app.

## Next

- [Getting started](getting-started.md), step by step
- [Helpdesk](example-app.md), a whole app to read
- [Architecture](architecture.md), when the app gets large
- [Deployment](deployment.md): one file to run, or Docker
