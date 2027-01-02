//! `#[controller]`: an `impl` block whose `async fn`s are route handlers.
//!
//! ```ignore
//! pub struct PostController;
//!
//! #[controller]
//! impl PostController {
//!     /// Every post.
//!     async fn index() -> Json<Vec<Post>> { /* ... */ }
//!
//!     /// One post.
//!     async fn show(Path(id): Path<i64>) -> Result<Json<Post>> { /* ... */ }
//!
//!     /// Publish a post.
//!     async fn publish(Path(id): Path<i64>) -> StatusCode { /* ... */ }
//! }
//!
//! // in src/routes/api.rs
//! route.resource("/posts", PostController);                   // index, show (and store, update... when present)
//! route.post("/posts/{id}/publish", PostController::publish); // any other method
//! ```
//!
//! Each `async fn` becomes a value (`PostController::show`) that can be
//! routed and that describes itself in the API docs (summary from the doc
//! comment, request and response types from the signature). Plain `fn`s stay
//! ordinary helpers.

use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::parse::ParseStream;
use syn::{Ident, ImplItem, ItemImpl, LitStr, Token, Visibility};

/// The methods [`Route::resource`] knows, in the order they are added.
const ACTIONS: &[&str] = &["index", "create", "store", "show", "edit", "update", "destroy"];

#[derive(Default)]
struct Args {
    tag: Option<LitStr>,
    resource: Option<LitStr>,
}

fn parse_args(input: ParseStream) -> syn::Result<Args> {
    let mut args = Args::default();
    while !input.is_empty() {
        let key: Ident = input.parse()?;
        input.parse::<Token![=]>()?;
        if key == "tag" {
            args.tag = Some(input.parse::<LitStr>()?);
        } else if key == "resource" {
            let path = input.parse::<LitStr>()?;
            if !path.value().starts_with('/') {
                return Err(syn::Error::new(path.span(), "the address starts with `/`, like `resource = \"/posts\"`"));
            }
            args.resource = Some(path);
        } else {
            return Err(syn::Error::new(key.span(), "unknown controller option; expected `tag = \"...\"` or `resource = \"/...\"`"));
        }
        if input.peek(Token![,]) {
            input.parse::<Token![,]>()?;
        }
    }
    Ok(args)
}

/// The address in `#[controller(resource = "/posts")]`.
pub fn resource_path(attr: &syn::Attribute) -> Option<LitStr> {
    match &attr.meta {
        syn::Meta::List(list) => syn::parse::Parser::parse2(parse_args, list.tokens.clone()).ok()?.resource,
        _ => None,
    }
}

pub fn expand(attr: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    let Args { tag: tag_arg, resource: resource_arg } = syn::parse::Parser::parse2(parse_args, attr)?;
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
    let tag = tag_arg.as_ref().map(LitStr::value).unwrap_or_else(|| base.clone());
    let op_prefix = snake(&base);
    let self_ty = imp.self_ty.clone();

    let mut handlers = Vec::new();
    let mut consts = Vec::new();
    let mut actions = Vec::new();
    for item in &mut imp.items {
        let ImplItem::Fn(f) = item else { continue };
        if f.sig.asyncness.is_none() {
            continue; // a helper
        }
        if let Some(recv) = f.sig.receiver() {
            return Err(syn::Error::new_spanned(
                recv,
                "controller methods take no `self`; share data with `.state(...)` and the `State<T>` extractor",
            ));
        }
        if !f.sig.generics.params.is_empty() {
            return Err(syn::Error::new_spanned(&f.sig.generics, "controller methods cannot be generic"));
        }
        let name = f.sig.ident.clone();
        let name_str = name.to_string();
        let operation_id = if op_prefix.is_empty() { name_str.clone() } else { format!("{op_prefix}_{name_str}") };
        let doc = crate::openapi::route_doc(&f.sig, &f.attrs, Some(tag.clone()).filter(|t| !t.is_empty()), operation_id);
        let docs: Vec<_> = f.attrs.iter().filter(|a| a.path().is_ident("doc")).cloned().collect();

        // The real function keeps its body under a hidden name; the public
        // name becomes a routable value with the same docs.
        let inner = format_ident!("__chy_{}", name);
        f.sig.ident = inner.clone();
        f.vis = Visibility::Inherited;
        f.attrs.push(syn::parse_quote!(#[doc(hidden)]));

        let handler = format_ident!("__chy_{}_{}", ty_name, name);
        let shown = format!("{ty_name}::{name_str}");
        consts.push(quote! {
            #(#docs)*
            #[allow(non_upper_case_globals)]
            pub const #name: #handler = #handler;
        });
        handlers.push(quote! {
            #[doc(hidden)]
            #[allow(non_camel_case_types)]
            #[derive(Clone, Copy, Debug)]
            pub struct #handler;

            impl ::chyabrung::Handler<::chyabrung::Documented> for #handler {
                fn call(&self, req: ::chyabrung::Request)
                    -> ::chyabrung::futures_util::future::BoxFuture<'static, ::chyabrung::Response> {
                    ::chyabrung::Handler::call(&<#self_ty>::#inner, req)
                }
                fn doc(&self, method: &str) -> ::core::option::Option<::chyabrung::RouteDoc> {
                    ::core::option::Option::Some(#doc)
                }
                fn name(&self) -> ::core::option::Option<::std::string::String> {
                    ::core::option::Option::Some(::std::string::String::from(#shown))
                }
            }
        });
        if ACTIONS.contains(&name_str.as_str()) {
            actions.push((ACTIONS.iter().position(|a| *a == name_str).unwrap_or(0), name, name_str));
        }
    }
    if handlers.is_empty() {
        return Err(syn::Error::new_spanned(&imp.self_ty, "this controller has no handlers; add an `async fn`"));
    }
    for c in consts {
        imp.items.push(syn::parse2(c)?);
    }

    if let (Some(path), true) = (&resource_arg, actions.is_empty()) {
        return Err(syn::Error::new(path.span(), format!("`resource` needs at least one of these methods: {}", ACTIONS.join(", "))));
    }
    let resource = if actions.is_empty() {
        quote!()
    } else {
        actions.sort_by_key(|(i, _, _)| *i);
        let calls = actions.iter().map(|(_, name, s)| quote!(route.resource_action(path, #s, <#self_ty>::#name);));
        quote! {
            impl ::chyabrung::ResourceRoutes for #self_ty {
                fn routes(self, route: &mut ::chyabrung::Route, path: &str) {
                    #(#calls)*
                }
            }
        }
    };

    Ok(quote! {
        #imp
        #(#handlers)*
        #resource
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
