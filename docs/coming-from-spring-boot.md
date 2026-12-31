# Coming from Spring Boot

The parts have other names, but you know them all: controllers, bean validation, entities,
repositories, security rules and scheduled tasks. There are no beans and no annotations that
work by reflection. The app is one program of its own, without a JVM.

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

| Spring Boot | Chyabrung |
|---|---|
| Spring Initializr | `chy new shop` |
| `pom.xml`, `build.gradle` | `Cargo.toml`; `chy add` turns on features |
| `@RestController`, `@GetMapping` | `#[controller]`, with the URLs in `src/routes/api.rs` ([Routing](routing.md)) |
| `@RequestBody @Valid` | a struct with `#[derive(Validate)]` as an argument ([Validation](validation.md)) |
| `@PathVariable`, `@RequestParam` | `Path(id): Path<i64>`, `Query(q): Query<Search>` |
| `@Entity`, `JpaRepository` | `#[model]` on a struct ([Models](models.md)) |
| Flyway, Liquibase | [Migrations](migrations.md) |
| `@Transactional` | `db.transaction(...)` ([Transactions](database.md#transactions-and-locking)) |
| `@Service`, `@Autowired` | a value in the state of the app ([State](architecture-state.md)) |
| Spring Security | `chy make:auth`, [guards](auth.md#guards-roles-and-permissions) and [policies](authorization.md) |
| `@PreAuthorize` | `user.authorize(PostPolicy::update, &post).await?` |
| `@ControllerAdvice` | return an `Error` ([Error handling](error-handling.md)) |
| Filters, interceptors | [Middleware](middleware.md) |
| `application.yml`, profiles | `.env` and `chyabrung.toml` ([Configuration](configuration.md)) |
| `@Scheduled` | [Scheduling](scheduling.md) |
| `@Async`, Spring Batch | [Jobs](jobs.md) |
| `@Cacheable` | `Cache::remember` ([Cache](cache.md#remember-get-it-or-compute-it-once)) |
| Spring Cloud Stream, `@KafkaListener` | [Services](services.md) |
| `RestClient`, `WebClient` | [HTTP client](http-client.md) |
| springdoc-openapi | [API docs](openapi.md) |
| Thymeleaf | [Views](views.md) |
| JUnit, MockMvc | `chy test` and `TestClient` ([Testing](testing.md)) |

## A controller

```java
@RestController
@RequestMapping("/posts")
class PostController {
    private final PostRepository posts;

    PostController(PostRepository posts) { this.posts = posts; }

    @GetMapping("/{id}")
    Post show(@PathVariable Long id) {
        return posts.findById(id)
            .orElseThrow(() -> new ResponseStatusException(HttpStatus.NOT_FOUND));
    }

    @PostMapping
    @ResponseStatus(HttpStatus.CREATED)
    Post store(@Valid @RequestBody PostRequest input) {
        return posts.save(new Post(input.title(), input.body()));
    }
}
```

```rust
// src/routes/api.rs
route.get("/posts/{post}", PostController::show);
route.post("/posts", PostController::store);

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

`post: Post` reads the row from the URL and answers `404` when it is missing. The repository is
gone: the model has the queries.

## An entity and its rules

```java
@Entity
class Post {
    @Id @GeneratedValue Long id;
    String title;
    @ManyToOne User author;
}

record PostRequest(@NotBlank @Size(max = 255) String title, String body) {}
```

```rust
#[model]
pub struct Post {
    pub id: i64,
    pub title: String,
    pub user_id: i64,
    #[belongs_to]
    pub author: Option<User>,
}

#[derive(Serialize, Deserialize, Validate)]
pub struct PostRequest {
    #[validate(required, max = 255)]
    pub title: String,
    pub user_id: i64,
}
```

## Queries

| Spring Data | Chyabrung |
|---|---|
| `posts.findById(id)` | `Post::find(id).await?`, a `404` when it is missing |
| `findByPublishedTrueOrderByCreatedAtDesc()` | `Post::query().where_("published", true).latest().get().await?` |
| `findAll(PageRequest.of(0, 20))` | `Post::query().paginate(1, 20).await?`; the first page is 1 |
| `@EntityGraph(attributePaths = "author")` | `Post::with(&["author"])` |
| `posts.save(post)` | `post.save().await?` |
| `@Query("...")` | the [query builder](query-builder.md), or [raw SQL](database.md) |

Would you rather keep queries in one place? `chy make:repository Post` makes a
[repository](architecture-patterns.md#repository).

## What is different

- **Nothing is saved by itself.** There is no session that watches entities. A change is written
  when you call `save`.
- **Relations are never loaded by surprise.** `post.author` is `None` until you load it with
  `with`. There is no `LazyInitializationException`.
- **What you need stands in the arguments** of a handler. There is no container, no proxy and no
  component scan. If a value was never added, the answer names it.
- **Threads:** handlers are `async`, much like virtual threads. A
  [slow calculation](concurrency.md#slow-calculations) belongs in its own thread.

## New in Rust

You will meet these on the first day:

| You see | It means |
|---|---|
| `.await` | wait here, and let the thread do other work in the meantime |
| `?` | on an error, stop here and send it as the answer, like an exception that goes up. But you see it |
| `Option<String>` | `Optional<String>`, also for fields; there is no `null` |
| `let mut post` | a value that may change; without `mut` it can't |
| `&post` | "you may look at it, but it stays mine" |
| `.clone()` | a copy. When the compiler says a value was moved, this is often the quick answer |

The compiler is strict, and says what to do. In return, an app that compiles rarely has a typo,
a forgotten `null` or a wrong type left in it. You do not need lifetimes or generics to build
an app.

## Next

- [Getting started](getting-started.md), step by step
- [Helpdesk](example-app.md), a whole app to read
- [Architecture](architecture.md): layers, modules and patterns
- [Services](services.md), for microservices
