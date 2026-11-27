//! Procedural macros for Chyabrung. Use them through the `chyabrung` crate:
//!
//! - `#[get("/path")]`, `#[post]`, `#[put]`, `#[patch]`, `#[delete]` — route attributes
//! - `#[derive(Validate)]` with `#[validate(required, email, min = 1, max = 10, regex = "..", custom = "fn", url, nested, message = "..")]`
//! - `#[derive(Model)]` with `#[model(table = "users", primary_key = "id")]`
//! - `#[server]` — server functions callable from components

use proc_macro::TokenStream;

mod file_routes;
mod model;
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

/// Derive `chyabrung::db::Model` for a struct.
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
/// App::new().pages(pages()).listen("0.0.0.0:3000").await;
/// ```
///
/// Page files export `pub fn page(cx: PageContext) -> impl IntoView` or
/// `pub async fn page(cx: PageContext) -> Result<impl IntoView>`; layouts
/// export `pub fn layout(children: AnyView) -> impl IntoView`.
#[proc_macro]
pub fn file_routes(input: TokenStream) -> TokenStream {
    file_routes::expand(input.into()).unwrap_or_else(syn::Error::into_compile_error).into()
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
