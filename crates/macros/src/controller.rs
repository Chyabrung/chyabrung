//! `#[controller("/prefix")]`: controllers that group routes under a prefix.
//!
//! ```ignore
//! pub struct PostController;
//!
//! #[controller("/posts")]
//! impl PostController {
//!     #[get("/")]
//!     async fn index() -> &'static str { "all posts" }
//!
//!     #[get("/:id", name = "posts.show")]
//!     async fn show(Path(id): Path<i64>) -> String { format!("post {id}") }
//! }
//!
//! App::new().mount(PostController);
//! ```
//!
//! The method attributes (`#[get]`, `#[post]`, ..., `#[route("METHOD", "/p")]`)
//! are read and removed by `#[controller]`; methods without one are left as
//! ordinary associated functions (helpers).

use crate::route::{method_tokens, parse_args};
use proc_macro2::TokenStream;
use quote::quote;
use syn::parse::ParseStream;
use syn::{Attribute, Expr, Ident, ImplItem, ItemImpl, LitStr, Token};

struct ControllerArgs {
    prefix: LitStr,
    middleware: Vec<Expr>,
    tag: Option<LitStr>,
}

fn parse_controller_args(input: ParseStream) -> syn::Result<ControllerArgs> {
    let prefix: LitStr = if input.is_empty() { LitStr::new("/", proc_macro2::Span::call_site()) } else { input.parse()? };
    if !prefix.value().starts_with('/') {
        return Err(syn::Error::new(prefix.span(), "controller prefixes must start with `/`"));
    }
    let mut middleware = Vec::new();
    let mut tag = None;
    while input.peek(Token![,]) {
        input.parse::<Token![,]>()?;
        if input.is_empty() {
            break;
        }
        let key: Ident = input.parse()?;
        input.parse::<Token![=]>()?;
        if key == "middleware" {
            middleware.push(input.parse::<Expr>()?);
        } else if key == "tag" {
            tag = Some(input.parse::<LitStr>()?);
        } else {
            return Err(syn::Error::new(
                key.span(),
                "unknown controller option; expected `middleware = <expr>` or `tag = \"...\"`",
            ));
        }
    }
    Ok(ControllerArgs { prefix, middleware, tag })
}

/// The HTTP method of a route attribute, by its last path segment
/// (so `#[get]` and `#[chyabrung::get]` both work). `Some(None)` is `#[route]`.
fn route_kind(attr: &Attribute) -> Option<Option<&'static str>> {
    let last = attr.path().segments.last()?.ident.to_string();
    Some(match last.as_str() {
        "get" => Some("GET"),
        "post" => Some("POST"),
        "put" => Some("PUT"),
        "patch" => Some("PATCH"),
        "delete" => Some("DELETE"),
        "head" => Some("HEAD"),
        "options" => Some("OPTIONS"),
        "route" => None,
        _ => return None,
    })
}

pub fn expand(attr: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    let args = syn::parse::Parser::parse2(parse_controller_args, attr)?;
    let mut imp: ItemImpl = syn::parse2(item)?;
    if let Some((_, path, _)) = &imp.trait_ {
        return Err(syn::Error::new_spanned(path, "`#[controller]` goes on an inherent `impl Type { ... }` block"));
    }
    if !imp.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(&imp.generics, "`#[controller]` does not support generic controllers"));
    }

    // OpenAPI tag and operationId prefix: `PostController` → "Post" / "post".
    let ty_name = match &*imp.self_ty {
        syn::Type::Path(p) => p.path.segments.last().map(|s| s.ident.to_string()).unwrap_or_default(),
        _ => String::new(),
    };
    let base = ty_name.strip_suffix("Controller").filter(|b| !b.is_empty()).unwrap_or(&ty_name).to_string();
    let tag = args.tag.as_ref().map(LitStr::value).unwrap_or_else(|| base.clone());
    let op_prefix = snake(&base);

    let mut routes = Vec::new();
    for item in &mut imp.items {
        let ImplItem::Fn(f) = item else { continue };
        let mut found = None;
        let mut kept = Vec::with_capacity(f.attrs.len());
        for a in f.attrs.drain(..) {
            match route_kind(&a) {
                Some(kind) if found.is_none() => found = Some((kind, a)),
                Some(_) => return Err(syn::Error::new_spanned(a, "a handler can have only one route attribute")),
                None => kept.push(a),
            }
        }
        f.attrs = kept;
        let Some((kind, a)) = found else { continue };

        if f.sig.asyncness.is_none() {
            return Err(syn::Error::new_spanned(f.sig.fn_token, "route handlers must be `async fn`"));
        }
        if let Some(recv) = f.sig.receiver() {
            return Err(syn::Error::new_spanned(
                recv,
                "controller handlers take no `self`; share data with `.state(...)` and the `State<T>` extractor",
            ));
        }
        let route_args = match &a.meta {
            syn::Meta::List(list) => {
                syn::parse::Parser::parse2(|input: ParseStream| parse_args(kind.is_some(), input), list.tokens.clone())?
            }
            _ => return Err(syn::Error::new_spanned(&a, "expected a path, e.g. `#[get(\"/\")]`")),
        };
        let method_str = match (kind, &route_args.method) {
            (Some(m), _) => m.to_string(),
            (None, Some(m)) => m.value().to_ascii_uppercase(),
            (None, None) => unreachable!("parse_args reads the method for #[route]"),
        };
        let method_ts = method_tokens(&method_str);
        let path = &route_args.path;
        let ident = &f.sig.ident;
        let name = route_args.name.as_ref().map(|n| quote!(.name(#n)));
        // Read before the rustdoc line below is added, so it stays out of the OpenAPI description.
        let doc_calls = crate::openapi::route_doc(
            &f.sig,
            &f.attrs,
            crate::openapi::DocCtx {
                method: &method_str,
                path: &crate::route::join(&args.prefix.value(), &path.value()),
                tag: Some(tag.clone()).filter(|t| !t.is_empty()),
                operation_id: if op_prefix.is_empty() { ident.to_string() } else { format!("{op_prefix}_{ident}") },
            },
        );
        let doc = format!("\n\nRoute `{method_str} {}` (relative to the controller prefix).", path.value());
        f.attrs.push(syn::parse_quote!(#[doc = #doc]));
        routes.push(quote!(.route(#method_ts, #path, Self::#ident) #name #doc_calls));
    }
    if routes.is_empty() {
        return Err(syn::Error::new_spanned(
            &imp.self_ty,
            "this controller has no routes; add `#[get(\"/\")]` (or `#[post]`, ...) to an `async fn`",
        ));
    }

    let self_ty = &imp.self_ty;
    let prefix = &args.prefix;
    let middleware = args.middleware.iter().map(|m| quote!(.middleware(#m)));
    Ok(quote! {
        #imp

        impl ::chyabrung::RouteDef for #self_ty {
            fn register(self, router: ::chyabrung::Router) -> ::chyabrung::Router {
                router.nest(#prefix, ::chyabrung::Router::new() #(#middleware)* #(#routes)*)
            }
        }
    })
}

fn snake(s: &str) -> String {
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if c.is_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}
