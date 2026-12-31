# Coming from NestJS

Controllers, DTOs with validation, guards, modules and microservices are all here. Two things
are lighter: there is no dependency injection container to set up, and one crate covers what
you would install as a dozen `@nestjs/...` packages.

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

| NestJS | Chyabrung |
|---|---|
| `nest generate resource` | `chy make:resource Post` |
| `@Controller()`, `@Get()` | `#[controller]`, with the URLs in `src/routes/api.rs` ([Routing](routing.md)) |
| DTO with `class-validator` | a struct with `#[derive(Validate)]` ([Validation](validation.md)) |
| `ValidationPipe` | always on: take the struct as an argument |
| `ParseIntPipe` | the type: `Path(id): Path<i64>` |
| `@Injectable()` providers | a service in the state of the app ([State](architecture-state.md)) |
| `@Module()` | a folder, `chy make:module Orders` ([Modules](architecture-modules.md)) |
| Guards | `require_auth()`, `require_role("admin")`, and [policies](authorization.md) |
| Interceptors, middleware | [Middleware](middleware.md): one kind for both |
| Exception filters | return an `Error` ([Error handling](error-handling.md)) |
| TypeORM, Prisma | [Models](models.md) and [migrations](migrations.md) |
| Passport, `@nestjs/jwt` | `chy make:auth`, [JWT](auth.md#jwt) |
| `@nestjs/swagger` | [API docs](openapi.md), without decorators |
| `@nestjs/bull` | [Jobs](jobs.md) |
| `@nestjs/schedule` | [Scheduling](scheduling.md) |
| `@nestjs/microservices` | [Services](services.md): Redis, NATS, RabbitMQ, Kafka, MQTT, gRPC |
| `@nestjs/graphql` | [GraphQL](graphql.md) |
| Gateways | [WebSockets](realtime.md) |
| `ConfigModule` | `.env` and `Config` ([Configuration](configuration.md)) |
| Jest, Supertest | `chy test` and `TestClient` ([Testing](testing.md)) |

## A controller

```ts
@Controller('posts')
export class PostsController {
  constructor(private readonly posts: PostsService) {}

  @Post()
  @UseGuards(AuthGuard)
  create(@Body() dto: CreatePostDto, @User() user: UserEntity) {
    return this.posts.create(user, dto);
  }

  @Get(':id')
  async findOne(@Param('id', ParseIntPipe) id: number) {
    const post = await this.posts.findOne(id);
    if (!post) throw new NotFoundException();
    return post;
  }
}
```

```rust
// src/routes/api.rs
route.post("/posts", PostController::store).middleware(require_auth());
route.get("/posts/{post}", PostController::show);

// src/controllers/post_controller.rs
#[controller]
impl PostController {
    async fn store(State(posts): State<PostService>, user: Auth, input: PostRequest) -> Result<Created<Post>> {
        Ok(Created(posts.create(&user, input).await?))
    }

    async fn show(post: Post) -> Post {
        post
    }
}
```

A handler asks for what it needs in its arguments. There is no constructor and no `this`.
`post: Post` reads the row from the URL and answers `404` when it is missing.

## A DTO

```ts
export class CreatePostDto {
  @IsNotEmpty() @MaxLength(255) title: string;
  @IsOptional() @IsEmail() contact?: string;
}
```

```rust
#[derive(Deserialize, Validate)]
pub struct PostRequest {
    #[validate(required, max = 255)]
    pub title: String,
    #[validate(email)]
    pub contact: Option<String>,
}
```

These types are real when the app runs. JSON with a wrong type never reaches your code.

## Services

```sh
chy make:service Payment
```

```rust
App::new().state(PaymentService::new())           // the provider

async fn pay(State(payment): State<PaymentService>) -> Result<NoContent> { /* ... */ }
```

There is one value of each type in the app, like a singleton provider. If you forget to add it,
the answer names what is missing.

Often you do not need a service: a model can be used anywhere, without injecting a repository.

## Queries

| TypeORM | Chyabrung |
|---|---|
| `repo.findOneBy({ id })` | `Post::query().where_("id", id).first().await?`, an `Option` |
| `repo.findOneByOrFail({ id })` | `Post::find(id).await?`, a `404` when it is missing |
| `repo.find({ where, relations: ['author'] })` | `Post::with(&["author"]).where_("published", true).get().await?` |
| `repo.save(post)` | `post.save().await?` |
| `repo.findAndCount({ skip, take })` | `Post::query().paginate(page, 20).await?` |
| `dataSource.transaction(...)` | [Transactions](database.md#transactions-and-locking) |

## What is different

- **All processor cores are used** by one program. You do not need a cluster or PM2.
- **A slow calculation does not stop everybody**, but it does hold up a few requests. See
  [Slow calculations](concurrency.md#slow-calculations).
- **There is no `node_modules`** on the server. `chy build` makes one file to run.

## New in Rust

You will meet these on the first day:

| You see | It means |
|---|---|
| `.await` | the same as in TypeScript, written behind the call |
| `?` | on an error, stop here and send it as the answer, as a thrown exception would |
| `Option<String>` | `string | null`, but you can't forget to check it |
| `let mut post` | a value that may change; without `mut` it can't |
| `&post` | "you may look at it, but it stays mine" |
| `.clone()` | a copy. When the compiler says a value was moved, this is often the quick answer |

The compiler is strict, and says what to do. In return, an app that compiles rarely has a typo,
a forgotten `undefined` or a wrong type left in it. You do not need lifetimes or generics to build
an app.

## Next

- [Getting started](getting-started.md), step by step
- [Helpdesk](example-app.md), a whole app to read
- [Services](services.md), for several apps that talk to each other
- [Architecture](architecture.md), when the app gets large
