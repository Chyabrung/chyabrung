//! Procedural macros for Chyabrung. Use them through the `chyabrung` crate:
//!
//! - `#[controller]` — controllers: the `async fn`s of an `impl` block become routable handlers
//! - `#[derive(ToSchema)]` — OpenAPI schemas (also emitted by `Validate` and `Model`)
//! - `#[derive(Validate)]` with `#[validate(required, email, min = 1, max = 10, regex = "..", custom = "fn", url, nested, message = "..")]`
//! - `#[derive(Model)]` with `#[model(table = "users", primary_key = "id")]`
//! - `#[server]` — server functions callable from components

use proc_macro::TokenStream;

mod controller;
mod file_routes;
mod migrations;
mod model;
mod openapi;
mod resource;
mod server;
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
#[proc_macro_attribute]
pub fn controller(attr: TokenStream, item: TokenStream) -> TokenStream {
    controller::expand(attr.into(), item.into())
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

/// Derive `chyabrung::openapi::ToSchema`: the type's JSON Schema in the
/// generated OpenAPI spec (see `App::openapi`).
///
/// `#[derive(Validate)]` and `#[derive(Model)]` already implement it, so do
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
/// Field rules: `required`, `email`, `url`, `min = N`, `max = N`,
/// `length(min = N, max = N)`, `regex = "pattern"`, `custom = "path::to::fn"`
/// (a `fn(&FieldType) -> Result<(), String>`), `nested`, and an optional
/// `message = "..."` overriding the message of every rule on that field.
#[proc_macro_derive(Validate, attributes(validate))]
pub fn derive_validate(input: TokenStream) -> TokenStream {
    validate::expand(syn::parse_macro_input!(input as syn::DeriveInput))
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Derive `chyabrung::db::Model` for a struct (and `ToSchema`, for the
/// OpenAPI spec; `#[model(no_schema)]` turns that off).
///
/// ```ignore
/// #[derive(Model, Serialize, Deserialize)]
/// #[model(table = "users")]           // default: snake_case plural of the struct name
/// struct User {
///     #[model(primary_key)]          // default: `id`
///     id: i64,
///     name: String,
/// }
/// ```
#[proc_macro_derive(Model, attributes(model))]
pub fn derive_model(input: TokenStream) -> TokenStream {
    model::expand(syn::parse_macro_input!(input as syn::DeriveInput))
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// File-based routing: scans `app/` (or the given directory)
/// and generates `pub fn pages() -> chyabrung::ui::Pages`.
///
/// ```ignore
/// chyabrung::ui::file_routes!();          // uses ./app
/// App::new().pages(pages()).listen("0.0.0.0:2007").await;
/// ```
///
/// Page files export `pub fn page(cx: PageContext) -> impl IntoView` or
/// `pub async fn page(cx: PageContext) -> Result<impl IntoView>`; layouts
/// export `pub fn layout(children: AnyView) -> impl IntoView`.
#[proc_macro]
pub fn file_routes(input: TokenStream) -> TokenStream {
    file_routes::expand(input.into()).unwrap_or_else(syn::Error::into_compile_error).into()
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

/// Turn an async function into a server function.
///
/// On the server the function runs as-is and is exposed at
/// `POST /_chy/fn/<name>`; in the browser (wasm32) its body is replaced by a
/// `fetch` call to that endpoint, so components can call backend code
/// directly. Arguments must be `Serialize + Deserialize`; the return type
/// must be `Result<T, E>` with `T: Serialize + DeserializeOwned`.
#[proc_macro_attribute]
pub fn server(attr: TokenStream, item: TokenStream) -> TokenStream {
    server::expand(attr.into(), item.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}
