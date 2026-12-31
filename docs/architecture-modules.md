# Modules

A module is a folder with everything about one subject, such as orders. To change something
about orders, you open one folder.

```sh
chy make:module Orders --fields "title,total:int"
chy db:migrate
chy test
```

You now have a JSON API at `/api/orders`, with a passing test.

## What is in it

```text
src/modules/orders/
  mod.rs          the door: its routes, and what others may use
  model.rs        Order: a row of the table
  request.rs      OrderRequest: what may come in, with its rules
  response.rs     OrderResource: how an order looks as JSON
  service.rs      OrderService: the work
  controller.rs   OrderController: takes a request, calls the service
migrations/..._create_orders_table.rs
tests/order.rs
```

`chy` also adds two lines to your app, so there is nothing to connect by hand:

```rust
// src/lib.rs
.state(modules::orders::OrderService::new())

// src/routes/api.rs
crate::modules::orders::routes(route);
```

The fields are written like for [`chy make:resource`](cli.md). With `--repository`, all queries
go into a file of their own:

```sh
chy make:module Orders --fields "title,total:int" --repository
```

See [Repository](architecture-patterns.md#repository) for when that helps.

## The door

`mod.rs` decides what the rest of the app can see. The files are private (`mod`), and only what
is named with `pub use` can be used from outside:

```rust
mod controller;
mod model;
mod service;

pub use controller::OrderController;
pub use model::Order;
pub use service::OrderService;

pub fn routes(route: &mut Route) {
    route.resource("/orders", OrderController);
}
```

The compiler checks this. Remove a `pub use`, and nobody outside can use that type anymore.

## Using another module

Ask its service, not its tables:

```rust
use crate::modules::products::ProductService;

async fn price(State(products): State<ProductService>, Path(id): Path<i64>) -> Result<Json<f64>> {
    Ok(Json(products.find(id).await?.price))
}
```

So the products module can change its tables, and orders does not notice. When two modules need
each other all the time, they may be one.

## Adding to a module

Pages, jobs and mail can live in the module too. Write the file, and add it to `mod.rs`:

```rust
mod jobs;
pub use jobs::SendInvoice;
```

Pages go into `routes`, but that function is under `/api`. Give pages their own, and call it in
`src/routes/web.rs`:

```rust
pub fn pages(route: &mut Route) {
    route.get("/orders", index).name("orders.page");
}
```

The other `chy make:` commands write to the folders by type, such as `src/jobs/`. Leave the file
there, or move it. `chy make:policy Order` and `chy make:repository Order` find a model in a
module by themselves.

Migrations stay together in `migrations/`, because they run in the order of their dates. Views
stay in `views/`: use a folder for each module, such as `views/orders/`.

## From an old app

You don't have to move everything. Make new subjects as modules, and move an old one when you
work on it:

1. Make the folder and move the files of the subject into it.
2. Write a `mod.rs` like the one above, and add `pub mod orders;` to `src/modules/mod.rs`.
3. Run `chy test`. The compiler names every place that still uses the old path.

## From module to service

Must orders become an app of its own one day? A module that others only use through its service
is already cut loose. Move the folder to a new app, and replace the calls with
[messages](services.md).
