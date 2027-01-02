# Design patterns

A pattern is a known answer to a problem that returns in many apps. It has a name, so that you
can talk about it. Use one when you have the problem, not because it exists.

Two patterns are about where your code goes, and have a `chy` command. The others are already in
Chyabrung, and you use them without noticing.

## Service

**The problem:** a page, the API and a nightly job all create an order. The same rules are now in
three places.

**The answer:** put them in one struct, and let all three call it.

```sh
chy make:service Order
```

This makes `src/services/order_service.rs` and adds it to your app in `src/lib.rs`. Write a
function for each thing it can do:

```rust
#[derive(Debug, Clone, Default)]
pub struct OrderService;

impl OrderService {
    pub fn new() -> Self {
        Self
    }

    pub async fn place(&self, input: &OrderRequest) -> Result<Order> {
        if input.total <= 0 {
            return Err(Error::bad_request("An order needs a total"));
        }
        Order::create(input).await
    }
}
```

Take it in any handler:

```rust
async fn store(State(orders): State<OrderService>, input: OrderRequest) -> Result<Created<Order>> {
    Ok(Created(orders.place(&input).await?))
}
```

A service knows nothing about requests or pages. So it also works in a job, and is easy to test.

**You don't need it** when only one handler does the work.

## Repository

**The problem:** the same long query is written in many places. Or the data comes from somewhere
else than your database, such as the API of another company.

**The answer:** one struct that has all the queries of a model.

```sh
chy make:repository Post
```

This makes `src/repositories/post_repository.rs`, with `page`, `find`, `create`, `update` and
`delete`, and adds it to your app. Add your own queries, with names that say what they mean:

```rust
impl PostRepository {
    pub async fn popular(&self) -> Result<Vec<Post>> {
        Post::query().where_op("views", ">", 1000).latest().limit(10).get().await
    }
}
```

```rust
async fn index(State(posts): State<PostRepository>) -> Result<View> {
    let posts = posts.popular().await?;
    Ok(view("posts.index", data! { posts }))
}
```

**You often don't need it.** [Models](models.md) already have `find`, `create` and `query`. A
query that is used twice can also be a function of the model.

### Together with a service

The service has the rules, the repository has the queries:

```rust
#[derive(Debug, Clone, Default)]
pub struct PostService {
    posts: PostRepository,
}

impl PostService {
    pub async fn rename(&self, id: i64, title: String) -> Result<Post> {
        let mut post = self.posts.find(id).await?;
        self.posts.update(&mut post, &json!({ "title": title })).await?;
        Ok(post)
    }
}
```

`chy make:module Posts --repository` makes both, already connected.

### Another source of data

To be able to change where the data comes from, describe it with a trait, and give the app one
that fits:

```rust
#[async_trait]
pub trait Rates: Send + Sync {
    async fn rate(&self, currency: &str) -> Result<f64>;
}

pub struct FixedRates;

#[async_trait]
impl Rates for FixedRates {
    async fn rate(&self, _currency: &str) -> Result<f64> {
        Ok(1.5)
    }
}

pub fn app() -> App {
    App::new().state(Arc::new(FixedRates) as Arc<dyn Rates>)
}

async fn convert(State(rates): State<Arc<dyn Rates>>) -> Result<String> {
    Ok(rates.rate("EUR").await?.to_string())
}
```

(`Arc` is `std::sync::Arc`.) In a test, give it one with fixed answers. For the database itself
this is not needed: every test already gets [a database of its own](testing-database.md).

## Patterns you already use

| Pattern | Means | In Chyabrung |
|---|---|---|
| MVC | data, page and logic apart | models, views, controllers |
| Active record | a row that can save itself | [`post.edit(..)`, `post.save()`](models.md) |
| Dependency injection | get what you need, don't make it | [handler arguments and `State`](architecture-state.md) |
| Chain of responsibility | steps that pass a request on | [middleware](middleware.md) |
| Data transfer object | a type for what comes in | [request types](validation.md) |
| Presenter | how something looks outside | [API resources](resources.md) |
| Policy | who may do what, in one place | [policies](authorization.md) |
| Observer | react when something happens | [model hooks](models.md), [events](services.md) |
| Command | work as a value, to run later | [jobs](jobs.md) |
| Strategy, or adapter | one way to use several kinds | the [cache](cache.md), [disks](storage.md) and message servers |
| Factory | make example data | [factories](factories.md) |
| Unit of work | all changes, or none | [transactions](database.md#transactions-and-locking) |
| Builder | set up something step by step | `App::new().state(..)`, queries |

## Patterns for big systems

These have no command. You can build them with what is there, but most apps never need them:

| Pattern | Means | Start from |
|---|---|---|
| CQRS | reading and writing have their own code | two services, one for each |
| Event sourcing | save what happened, not only the result | a table that only gets new rows |
| Outbox | an event is never lost | a table for events, written in the same transaction, and a job that sends them |
| Saga | undo steps in several services | [events](services.md), with one that takes a step back |

## Which one do I need?

| I notice | Use |
|---|---|
| a handler that is too long | a service |
| the same rule in two places | a service |
| the same query in many places | a function of the model, or a repository |
| visitors wait for slow work | a [job](jobs.md) |
| `if user.id == ...` everywhere | a [policy](authorization.md) |
| one change takes me through many folders | a [module](architecture-modules.md) |
