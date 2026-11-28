//! Procedural macros for Chyabrung. Use them through the `chyabrung` crate:
//!
//! - `#[get("/path")]`, `#[post]`, `#[put]`, `#[patch]`, `#[delete]` — route attributes
//! - `#[controller("/prefix")]` — controllers: route attributes on the methods of an `impl` block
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
mod route;
mod server;
mod validate;

macro_rules! route_attr {
    ($($name:ident => $method:literal),*) => {
        $(
            #[doc = concat!("Declare a `", $method, "` route: `#[", stringify!($name), "(\"/path\")]` or `#[", stringify!($name), "(\"/path\", name = \"route.name\")]`.\n\nThe function becomes a value you register with `App::mount(fn_name)`.")]
            #[proc_macro_attribute]
            pub fn $name(attr: TokenStream, item: TokenStream) -> TokenStream {
                route::expand(Some($method), attr.into(), item.into())
                    .unwrap_or_else(syn::Error::into_compile_error)
                    .into()
            }
        )*
    };
}

route_attr!(get => "GET", post => "POST", put => "PUT", patch => "PATCH", delete => "DELETE", head => "HEAD", options => "OPTIONS");

/// Declare a route with an explicit method: `#[route("GET", "/path")]`.
#[proc_macro_attribute]
pub fn route(attr: TokenStream, item: TokenStream) -> TokenStream {
    route::expand(None, attr.into(), item.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// A controller: an `impl` block whose `async fn`s carry route
/// attributes, all served under one prefix.
///
/// ```ignore
/// pub struct PostController;
///
/// #[controller("/posts")]                         // or `#[controller("/posts", middleware = auth())]`
/// impl PostController {
///     #[get("/")]
///     async fn index(State(db): State<Db>) -> Result<Json<Vec<Post>>> { /* ... */ }
///
///     #[get("/:id", name = "posts.show")]
///     async fn show(Path(id): Path<i64>) -> String { format!("post {id}") }
///
///     #[post("/")]
///     async fn store(Json(input): Json<NewPost>) -> StatusCode { /* ... */ }
/// }
///
/// App::new().mount(PostController);           // GET /posts, GET /posts/:id, POST /posts
/// ```
///
/// Handlers are associated functions (no `self`): share data through
/// `.state(...)` and `State<T>`. Methods without a route attribute stay
/// ordinary helpers. `middleware = expr` (repeatable) applies to every route
/// of the controller.
#[proc_macro_attribute]
pub fn controller(attr: TokenStream, item: TokenStream) -> TokenStream {
    controller::expand(attr.into(), item.into())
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
