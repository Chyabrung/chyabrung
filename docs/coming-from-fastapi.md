# Coming from FastAPI

The best idea of FastAPI is here too: write down the types, and get validation and API docs for
free. The rest of a web app is included as well: models, migrations, login, jobs and pages.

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

Open `/docs`, as you are used to.

## Where things are

| FastAPI | Chyabrung |
|---|---|
| `uvicorn main:app --reload` | `chy dev` |
| `@app.get("/posts")` | `route.get("/posts", index)` ([Routing](routing.md)) |
| `APIRouter(prefix="/api")` | `route.prefix("/api").group(...)` |
| Pydantic model for a body | a struct with `#[derive(Validate)]` ([Validation](validation.md)) |
| `response_model` | the return type, or an [API resource](resources.md) |
| Path and query parameters | `Path(id): Path<i64>`, `Query(q): Query<Search>` ([Extractors](extractors.md)) |
| `Depends(get_db)` | `db: Db` as an argument, or just use the model |
| `Depends(get_current_user)` | `user: Auth<User>` |
| Other dependencies | `.state(value)`, then `State(x): State<T>` ([State](architecture-state.md)) |
| `HTTPException(404)` | `Err(Error::not_found("No such post"))` ([Error handling](error-handling.md)) |
| SQLAlchemy, SQLModel | [Models](models.md) |
| Alembic | [Migrations](migrations.md) |
| `OAuth2PasswordBearer`, JWT | `chy make:auth`, [JWT](auth.md#jwt), [API tokens](api-tokens.md) |
| `BackgroundTasks` | [Work after the answer](concurrency.md#work-after-the-answer) |
| Celery, ARQ | [Jobs](jobs.md) and [scheduling](scheduling.md) |
| Middleware, `CORSMiddleware` | [Middleware](middleware.md) |
| `pydantic-settings` | `.env` and `Config` ([Configuration](configuration.md)) |
| `httpx` | [HTTP client](http-client.md) |
| `WebSocket`, `StreamingResponse` | [WebSockets and server-sent events](realtime.md) |
| `TestClient` | `TestClient` ([Testing](testing.md)) |

## A route

```python
class PostRequest(BaseModel):
    title: str = Field(min_length=1, max_length=255)
    contact: EmailStr | None = None

@app.post("/posts", status_code=201)
async def store(
    data: PostRequest,
    user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
) -> PostOut:
    post = Post(title=data.title, user_id=user.id)
    db.add(post)
    await db.commit()
    return post

@app.get("/posts/{post_id}")
async def show(post_id: int, db: AsyncSession = Depends(get_db)) -> PostOut:
    post = await db.get(Post, post_id)
    if post is None:
        raise HTTPException(404)
    return post
```

```rust
#[derive(Deserialize, Validate)]
pub struct PostRequest {
    #[validate(required, max = 255)]
    pub title: String,
    #[validate(email)]
    pub contact: Option<String>,
}

async fn store(user: Auth<User>, input: PostRequest) -> Result<Created<Post>> {
    let post = Post::create(&json!({ "title": input.title, "user_id": user.id })).await?;
    Ok(Created(post))
}

async fn show(post: Post) -> Post {
    post
}

pub fn routes(route: &mut Route) {
    route.post("/posts", store);
    route.get("/posts/{post}", show);
}
```

The arguments of a handler are its dependencies. `post: Post` reads the row from the URL and
answers `404` when it is missing. The body comes last in the list.

The [API docs](openapi.md) come from these types. The comment above a handler is its description.

## Errors

A failed rule answers `422`, as in FastAPI, with one entry per field:

```json
{ "error": { "status": 422, "code": "validation_failed", "details": { "fields": { "title": ["..."] } } } }
```

## Queries

| SQLAlchemy | Chyabrung |
|---|---|
| `await db.get(Post, 1)` | `Post::find(1).await?` |
| `select(Post).where(Post.published)` | `Post::query().where_("published", true).get().await?` |
| `.order_by(Post.created_at.desc()).limit(10)` | `.latest().limit(10)` |
| `selectinload(Post.author)` | `Post::with(&["author"])` |
| `await db.commit()` | not needed: `create` and `save` write at once |
| `async with db.begin():` | [Transactions](database.md#transactions-and-locking) |

## What is different

- **All types are checked before the app starts**, in your whole program and not only at its edge.
- **One program uses all processor cores.** You do not choose a number of workers.
- **Every handler is `async`.** A [slow calculation](concurrency.md#slow-calculations) belongs in
  its own thread, just like in Python.
- **After a change, Rust compiles.** `chy dev` does it on every save.
- **Python's data and AI packages have no copy here.** Keep that part in Python and call it with
  the [HTTP client](http-client.md) or a [service](services.md).

## New in Rust

You will meet these on the first day:

| You see | It means |
|---|---|
| `.await` | the same as in Python, written behind the call |
| `?` | on an error, stop here and send it as the answer, like an exception that goes up |
| `Option<String>` | `str | None`, and the compiler makes sure you check |
| `let mut post` | a value that may change; without `mut` it can't |
| `&post` | "you may look at it, but it stays mine" |
| `.clone()` | a copy. When the compiler says a value was moved, this is often the quick answer |

The compiler is strict, and says what to do. In return, an app that compiles rarely has a typo,
a forgotten `None` or a wrong type left in it. You do not need lifetimes or generics to build
an app.

## Next

- [Getting started](getting-started.md), step by step
- [Helpdesk](example-app.md), a whole app to read
- [API docs](openapi.md), more descriptions and examples
- [API resources](resources.md), for what `response_model` does
