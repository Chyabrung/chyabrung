//! Procedural macros for Chyabrung. Use them through the `chyabrung` crate:
//!
//! - `#[controller]` — controllers: the `async fn`s of an `impl` block become routable handlers
//! - `#[derive(ToSchema)]` — OpenAPI schemas (also emitted by `Validate` and `#[model]`)
//! - `#[derive(Validate)]` with `#[validate(required, email, min = 1, max = 10, regex = "..", custom = "fn", url, nested, message = "..")]`
//! - `#[live]` — live pages: a struct with the state, and an `impl` with the actions its view calls
//! - `#[model]` — models: one struct per table, with `#[has_many]`-style relations
//! - `#[policy]` — who may do what: `user.authorize(PostPolicy::update, &post)`
//! - `#[test]` — async tests with an empty cache and a clock that `travel` moves

use proc_macro::TokenStream;

mod controller;
mod controllers;
mod graphql;
mod live;
mod migrations;
mod model;
mod openapi;
mod plugin_views;
mod policy;
mod resource;
mod validate;

/// A controller: an `impl` block whose `async fn`s are route handlers.
///
/// ```ignore
/// pub struct PostController;
///
/// #[controller]
/// impl PostController {
///     /// Every post.
///     async fn index() -> Result<Json<Vec<Post>>> { /* ... */ }
///
///     /// One post.
///     async fn show(Path(id): Path<i64>) -> Result<Json<Post>> { /* ... */ }
///
///     /// Publish a post.
///     async fn publish(Path(id): Path<i64>) -> StatusCode { /* ... */ }
/// }
///
/// // in src/routes/api.rs
/// route.resource("/posts", PostController);                    // GET /posts, GET /posts/{id}
/// route.post("/posts/{id}/publish", PostController::publish);  // any other method
/// ```
///
/// - Each `async fn` becomes a value like `PostController::show` that you
///   pass to `route.get(...)`. Its doc comment and signature describe it in
///   the API docs.
/// - Methods named `index`, `create`, `store`, `show`, `edit`, `update` and
///   `destroy` are what `route.resource(...)` adds.
/// - Handlers take no `self`: share data with `.state(...)` and `State<T>`.
///   Plain (non-`async`) `fn`s stay ordinary helpers.
/// - `#[controller(tag = "Blog")]` sets the API docs group (default: the
///   type name without `Controller`).
/// - `#[controller(resource = "/posts")]` lets [`controllers!`] add the routes.
#[proc_macro_attribute]
pub fn controller(attr: TokenStream, item: TokenStream) -> TokenStream {
    controller::expand(attr.into(), item.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// The routes of every controller with an address:
///
/// ```ignore
/// #[controller(resource = "/posts")]
/// impl PostController { /* index, show, ... */ }
///
/// // in src/routes/api.rs
/// route.controllers(controllers!());                            // all of src/controllers
/// route.middleware(require_role("admin")).group(controllers!("src/controllers/admin"));
/// ```
///
/// Reads the folder while compiling, with its subfolders. Each one is added
/// like `route.resource("/posts", PostController)`. Controllers without
/// `resource` are left out.
#[proc_macro]
pub fn controllers(input: TokenStream) -> TokenStream {
    controllers::expand(input.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Make an API resource: how a model looks as JSON in your API.
///
/// ```ignore
/// #[resource(Post)]
/// pub struct PostResource;
///
/// impl JsonResource for PostResource {
///     fn to_array(&self) -> JsonValue {
///         json!({ "id": self.id, "title": self.title })   // `self` reads the Post
///     }
/// }
/// ```
///
/// Return `PostResource::make(post)` or `PostResource::collection(posts)` from a
/// handler. See `chyabrung::resource` for `when`, `merge_when` and `when_loaded`.
#[proc_macro_attribute]
pub fn resource(attr: TokenStream, item: TokenStream) -> TokenStream {
    resource::expand(attr.into(), item.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// A live page: `chy:click="add(1)"` in its view calls `add` on the server.
///
/// ```ignore
/// #[live]
/// pub struct TodoList {
///     title: String,
/// }
///
/// #[live]
/// impl TodoList {
///     async fn add(&mut self, user: Auth<User>) -> Result<()> {
///         Todo::create(&json!({ "title": self.title, "user_id": user.id })).await?;
///         self.title.clear();
///         Ok(())
///     }
///
///     async fn render(&self) -> Result<View> {
///         let todos = Todo::query().get().await?;
///         Ok(view("todos", data! { todos }))
///     }
/// }
///
/// route.live("/todos", TodoList);
/// ```
///
/// - On the struct: the fields are the state, and the view can use them. They
///   start empty; `async fn mount(&mut self, ...)` can fill them when the page opens.
/// - On the `impl`: `render` shows the view, and **the browser can call every
///   other `async fn`**. Plain `fn`s are helpers it cannot call.
/// - Arguments that can be read from the request (`Auth<User>`, `Session`,
///   `Path<i64>`) are; the rest come from the brackets in the view.
/// - Actions return nothing, a `Redirect`, or a `Result` of one.
#[proc_macro_attribute]
pub fn live(attr: TokenStream, item: TokenStream) -> TokenStream {
    live::expand(attr.into(), item.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Derive `chyabrung::openapi::ToSchema`: the type's JSON Schema in the
/// generated OpenAPI spec (see `App::openapi`).
///
/// `#[derive(Validate)]` and `#[model]` already implement it, so do
/// not add it next to them; use it for other types that appear in requests
/// or responses. Doc comments become descriptions, and
/// `#[serde(rename, rename_all, skip, default)]` are respected. Enums must
/// have unit variants only (a string enum).
#[proc_macro_derive(ToSchema)]
pub fn derive_to_schema(input: TokenStream) -> TokenStream {
    let input = syn::parse_macro_input!(input as syn::DeriveInput);
    if openapi::has_validate_rules(&input) {
        return TokenStream::new(); // `#[derive(Validate)]` emits it, with the rules as constraints
    }
    openapi::derive_schema(&input, openapi::Side::Output, |_| proc_macro2::TokenStream::new())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Derive `chyabrung::validation::Validate`.
///
/// Field rules:
///
/// - filled in: `required`, `required_if(field, "value")`, `required_unless`,
///   `required_with(field)`, `required_with_all`, `required_without`,
///   `required_without_all`, `prohibited`, `prohibited_if`
/// - yes and no: `accepted`, `accepted_if(field, "value")`, `declined`
/// - values: `one_of("a", "b")`, `not_one_of`, `same(field)`, `different(field)`, `confirmed`
/// - text: `email`, `url`, `alpha`, `alpha_num`, `alpha_dash`, `ascii`,
///   `lowercase`, `uppercase`, `starts_with("a")`, `ends_with`,
///   `doesnt_start_with`, `doesnt_end_with`, `digits = N`,
///   `digits(min = N, max = N)`, `regex = ".."`, `not_regex = ".."`, `timezone`,
///   `uuid`, `ulid`, `json`, `ip`, `ipv4`, `ipv6`, `mac_address`, `hex_color`
/// - size: `min = N`, `max = N`, `length(min = N, max = N)`, `size = N`
/// - numbers: `gt(0)` or `gt(field)`, `gte`, `lt`, `lte`, `multiple_of = N`, `max_decimals = N`
/// - passwords: `password(min = N, letters, mixed_case, numbers, symbols)`, `current_password`
/// - database: `unique("table", "column")`, `exists("table", "column")`
/// - dates: `after(field)`, `after_or_equal`, `before`, `before_or_equal`,
///   `date_equals`, `after_today`, `today_or_after`, `before_today`,
///   `today_or_before`, `date`, `datetime`, `date_format("..")`
/// - files: `image`, `extensions = ".."`, `min_kilobytes = N`, `max_kilobytes = N`, `dimensions(..)`
/// - lists and structs: `each(..)`, `distinct`, `nested`
/// - your own: `custom = "path::to::fn"` (a `fn(&FieldType) -> Result<(), String>`)
///
/// `label = ".."` names the field in messages, and `message = ".."` replaces
/// the message of every rule on that field.
///
/// On the struct, `#[validate(authorize(PostPolicy::update, route("post")))]`
/// checks a policy before the input is read; `route("post")` is the record of
/// the `{post}` URL parameter, and plain `route` finds it like a `post: Post`
/// argument does.
#[proc_macro_derive(Validate, attributes(validate))]
pub fn derive_validate(input: TokenStream) -> TokenStream {
    validate::expand(syn::parse_macro_input!(input as syn::DeriveInput))
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// A policy: functions that say who may do what with a record.
///
/// ```ignore
/// pub struct PostPolicy;
///
/// #[policy]
/// impl PostPolicy {
///     fn before(user: &User) -> Option<bool> {
///         user.is_admin.then_some(true)                  // admins may do everything
///     }
///     pub fn view(user: Option<&User>, post: &Post) -> bool {
///         post.published || user.is_some_and(|u| u.id == post.user_id)
///     }
///     pub fn create(user: &User) -> bool {
///         user.email_verified
///     }
///     pub fn update(user: &User, post: &Post) -> Access {
///         if user.id == post.user_id { Access::allow() } else { Access::deny("You do not own this post.") }
///     }
/// }
///
/// user.authorize(PostPolicy::update, &post).await?;      // stops with 403
/// if user.can(PostPolicy::create, ()).await? { /* ... */ }
/// ```
///
/// - The first argument is the user: `&User`, or `Option<&User>` to also
///   answer for guests, who are denied otherwise. The records follow.
/// - Functions return `bool`, `Access`, or a `Result` of one, and may be `async`.
/// - `before` runs first: `Some(true)` allows, `Some(false)` denies, `None`
///   asks the function. Add `ability: &str` to know which one is asked.
/// - Every function here is an ability; put helpers in another `impl` block.
#[proc_macro_attribute]
pub fn policy(attr: TokenStream, item: TokenStream) -> TokenStream {
    policy::expand(attr.into(), item.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// A model: a struct that is a database table.
///
/// ```ignore
/// #[model]
/// pub struct Post {
///     pub id: i64,
///     pub user_id: i64,
///     pub title: String,
///     pub created_at: Option<String>,
///     pub updated_at: Option<String>,
///
///     #[belongs_to]
///     pub author: Option<User>,
///     #[has_many]
///     pub comments: Vec<Comment>,
/// }
///
/// let post = Post::find(1).await?;
/// let comments = post.comments().latest().get().await?;
/// let posts = Post::with(&["author"]).get().await?;              // fills `post.author`
/// post.comments().create(&json!({ "body": "Nice!" })).await?;   // sets `post_id`
/// ```
///
/// - The table is the plural of the struct name (`posts`); the key is `id`.
/// - `created_at` + `updated_at` fields are filled for you; a `deleted_at`
///   field turns on soft deletes.
/// - Relations: `#[has_many]`, `#[has_one]`, `#[belongs_to]`,
///   `#[belongs_to_many]`, `#[morph_many(name = "..")]`, `#[morph_one(name = "..")]`.
///   Each becomes a method returning a query. `#[morph_to]` on a
///   `commentable_type` field adds `comment.commentable::<Post>()`, and
///   `#[morph_to(name = "commentable")]` on a `post: Option<Post>` field loads the
///   post a comment belongs to. Keys follow the names
///   (`posts.user_id`, pivot `role_user`); set them with `foreign_key`,
///   `local_key`, `owner_key`, `pivot`, `foreign_pivot_key` or `related_pivot_key`.
/// - `#[primary_key]` marks another key field; `#[not_column]` a field that is
///   not in the table. A `posts_count` field next to `posts` is filled by `with_count`,
///   `posts_exists` by `with_exists` and `posts_sum_price` by `with_sum`.
/// - Options: `#[model(table = "..", primary_key = "..", fillable = [..], guarded = [..],
///   searchable = [..], morph_name = "..", hooks, no_schema)]`.
///
/// `Debug`, `Clone`, `Serialize` and `Deserialize` are derived for you, and
/// the OpenAPI schema too (`no_schema` turns it off).
#[proc_macro_attribute]
pub fn model(attr: TokenStream, item: TokenStream) -> TokenStream {
    model::expand(attr.into(), item.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// The app's migrations, collected from `migrations/` at compile time.
///
/// ```ignore
/// pub fn migrator() -> Migrator {
///     chyabrung::db::migrations!()          // or migrations!("database/migrations")
/// }
/// ```
///
/// Each `migrations/<timestamp>_<name>.rs` file has two functions:
///
/// ```ignore
/// use chyabrung::db::Schema;
///
/// pub fn up(schema: &mut Schema) {
///     schema.create("posts", |table| {
///         table.id();
///         table.string("title");
///         table.timestamps();
///     });
/// }
///
/// pub fn down(schema: &mut Schema) {
///     schema.drop_if_exists("posts");
/// }
/// ```
///
/// They run in file-name order. Files added later are picked up on the next
/// build (`chy make:migration` takes care of that, and new projects include a
/// `build.rs` for files added by hand).
#[proc_macro]
pub fn migrations(input: TokenStream) -> TokenStream {
    migrations::expand(input.into()).unwrap_or_else(syn::Error::into_compile_error).into()
}

/// An async test. Like `#[tokio::test]`, and each test also gets its own
/// empty memory cache (whatever `CACHE_STORE` says) and its own clock, which
/// `chyabrung_testing::travel(5.minutes())` moves forward instead of sleeping.
///
/// ```ignore
/// #[chyabrung::test]
/// async fn counts_posts() {
///     Cache::put("k", 1, 1.minutes()).await.unwrap();
///     travel(2.minutes());
///     assert!(Cache::missing("k").await.unwrap());
/// }
/// ```
///
/// Arguments go to `tokio::test`: `#[chyabrung::test(flavor = "multi_thread")]`.
#[proc_macro_attribute]
pub fn test(attr: TokenStream, item: TokenStream) -> TokenStream {
    let args = proc_macro2::TokenStream::from(attr);
    let mut f = syn::parse_macro_input!(item as syn::ItemFn);
    if f.sig.asyncness.is_none() {
        return syn::Error::new_spanned(f.sig.fn_token, "#[chyabrung::test] goes on an `async fn`").to_compile_error().into();
    }
    let block = &f.block;
    let wrapped: syn::Block = syn::parse_quote!({ ::chyabrung::__private::test_scope(async move #block).await });
    *f.block = wrapped;
    let extra = if args.is_empty() { quote::quote!() } else { quote::quote!(, #args) };
    quote::quote!(
        #[::chyabrung::tokio::test(crate = "::chyabrung::tokio" #extra)]
        #f
    )
    .into()
}

/// A GraphQL type: `#[graphql::object]`.
///
/// - On an `impl` block, every `async fn` is a field, and its arguments are the
///   arguments of the field. `Auth<User>`, `Session`, `State<T>`, `Db` and the
///   like come from the request; mark other extractors with `#[request]`.
///   Inputs with `#[validate]` rules are checked first.
/// - On a struct, every struct field is a field.
#[proc_macro_attribute]
pub fn graphql_object(attr: TokenStream, item: TokenStream) -> TokenStream {
    graphql::object(attr.into(), item.into()).unwrap_or_else(syn::Error::into_compile_error).into()
}

/// Data a GraphQL client sends: `#[graphql::input]` on a struct.
#[proc_macro_attribute]
pub fn graphql_input(attr: TokenStream, item: TokenStream) -> TokenStream {
    graphql::input(attr.into(), item.into()).unwrap_or_else(syn::Error::into_compile_error).into()
}

/// A GraphQL enum: `#[graphql::choices]` on an enum without data.
#[proc_macro_attribute]
pub fn graphql_choices(attr: TokenStream, item: TokenStream) -> TokenStream {
    graphql::choices(attr.into(), item.into()).unwrap_or_else(syn::Error::into_compile_error).into()
}

/// GraphQL subscriptions: `#[graphql::subscription]` on an `impl` block whose
/// `async fn`s return a stream.
#[proc_macro_attribute]
pub fn graphql_subscription(attr: TokenStream, item: TokenStream) -> TokenStream {
    graphql::subscription(attr.into(), item.into()).unwrap_or_else(syn::Error::into_compile_error).into()
}

/// More GraphQL fields for a model with `#[model(graphql(fields))]`:
/// `#[graphql::fields]` on `impl Post { ... }`, in the file of the model.
#[proc_macro_attribute]
pub fn graphql_fields(attr: TokenStream, item: TokenStream) -> TokenStream {
    graphql::fields(attr.into(), item.into()).unwrap_or_else(syn::Error::into_compile_error).into()
}

/// The views of a plugin: every `views/**/*.chy.rs` of its crate, in the
/// program itself. `views!("pages")` is another folder.
///
/// ```ignore
/// fn views(&self) -> PluginViews {
///     chyabrung::plugin::views!()
/// }
/// ```
#[proc_macro]
pub fn plugin_views(input: TokenStream) -> TokenStream {
    plugin_views::expand(input.into()).unwrap_or_else(syn::Error::into_compile_error).into()
}
