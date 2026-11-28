use proc_macro2::TokenStream;
use quote::quote;
use syn::parse::ParseStream;
use syn::{Ident, ItemFn, LitStr, Token};

pub(crate) struct RouteArgs {
    pub(crate) method: Option<LitStr>,
    pub(crate) path: LitStr,
    pub(crate) name: Option<LitStr>,
}

pub(crate) fn parse_args(has_method: bool, input: ParseStream) -> syn::Result<RouteArgs> {
    let method = if has_method {
        None
    } else {
        let m: LitStr = input.parse()?;
        input.parse::<Token![,]>()?;
        Some(m)
    };
    let path: LitStr = input.parse()?;
    let mut name = None;
    while input.peek(Token![,]) {
        input.parse::<Token![,]>()?;
        if input.is_empty() {
            break;
        }
        let key: Ident = input.parse()?;
        input.parse::<Token![=]>()?;
        let val: LitStr = input.parse()?;
        if key == "name" {
            name = Some(val);
        } else {
            return Err(syn::Error::new(key.span(), "unknown route option; expected `name = \"...\"`"));
        }
    }
    if !path.value().starts_with('/') {
        return Err(syn::Error::new(path.span(), "route paths must start with `/`"));
    }
    Ok(RouteArgs { method, path, name })
}

pub fn expand(method: Option<&str>, attr: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    let args = syn::parse::Parser::parse2(|input: ParseStream| parse_args(method.is_some(), input), attr)?;
    let func: ItemFn = syn::parse2(item)?;
    if func.sig.asyncness.is_none() {
        return Err(syn::Error::new_spanned(func.sig.fn_token, "route handlers must be `async fn`"));
    }
    let vis = &func.vis;
    let ident = &func.sig.ident;
    let method_str = match (method, &args.method) {
        (Some(m), _) => m.to_string(),
        (None, Some(m)) => m.value().to_ascii_uppercase(),
        (None, None) => return Err(syn::Error::new(proc_macro2::Span::call_site(), "missing method")),
    };
    let method_ts = method_tokens(&method_str);
    let path = &args.path;
    let name = args.name.as_ref().map(|n| quote!(.name(#n)));
    let doc_calls = crate::openapi::route_doc(
        &func.sig,
        &func.attrs,
        crate::openapi::DocCtx { method: &method_str, path: &path.value(), tag: None, operation_id: ident.to_string() },
    );
    let doc = format!("Route `{method_str} {}` (register with `App::mount({ident})`).", path.value());
    Ok(quote! {
        #[doc = #doc]
        #[allow(non_camel_case_types)]
        #[derive(Clone, Copy, Debug, Default)]
        #vis struct #ident;

        impl ::chyabrung::RouteDef for #ident {
            fn register(self, router: ::chyabrung::Router) -> ::chyabrung::Router {
                #func
                router.route(#method_ts, #path, #ident) #name #doc_calls
            }
        }
    })
}

/// `::chyabrung::http::Method::GET` etc. for a method name.
pub(crate) fn method_tokens(method: &str) -> TokenStream {
    match method {
        "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD" | "OPTIONS" => {
            let ident = Ident::new(method, proc_macro2::Span::call_site());
            quote!(::chyabrung::http::Method::#ident)
        }
        other => {
            let lit = LitStr::new(other, proc_macro2::Span::call_site());
            quote!(::chyabrung::http::Method::from_bytes(#lit.as_bytes()).unwrap_or(::chyabrung::http::Method::GET))
        }
    }
}

/// Join a controller prefix and a route path (`/posts` + `/:id`).
pub(crate) fn join(prefix: &str, path: &str) -> String {
    let p = format!("{}/{}", prefix.trim_end_matches('/'), path.trim_start_matches('/'));
    let p = p.trim_end_matches('/');
    if p.is_empty() { "/".into() } else { p.to_string() }
}
