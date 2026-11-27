use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::parse::ParseStream;
use syn::{FnArg, Ident, ItemFn, LitStr, Pat, Token};

pub fn expand(attr: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    let mut custom_name: Option<LitStr> = None;
    syn::parse::Parser::parse2(
        |input: ParseStream| {
            while !input.is_empty() {
                let key: Ident = input.parse()?;
                input.parse::<Token![=]>()?;
                let v: LitStr = input.parse()?;
                if key == "name" {
                    custom_name = Some(v);
                } else {
                    return Err(syn::Error::new(key.span(), "unknown option; expected `name = \"...\"`"));
                }
                if input.peek(Token![,]) {
                    input.parse::<Token![,]>()?;
                }
            }
            Ok(())
        },
        attr,
    )?;

    let func: ItemFn = syn::parse2(item)?;
    if func.sig.asyncness.is_none() {
        return Err(syn::Error::new_spanned(func.sig.fn_token, "server functions must be `async fn`"));
    }
    if matches!(func.sig.output, syn::ReturnType::Default) {
        return Err(syn::Error::new_spanned(
            &func.sig,
            "server functions must return `Result<T, E>` (e.g. `Result<T, ServerFnError>`)",
        ));
    }
    let ident = &func.sig.ident;
    let vis = &func.vis;
    let name = custom_name.unwrap_or_else(|| LitStr::new(&ident.to_string(), ident.span()));
    let mut names = Vec::new();
    let mut types = Vec::new();
    for arg in &func.sig.inputs {
        match arg {
            FnArg::Receiver(r) => return Err(syn::Error::new_spanned(r, "server functions cannot take `self`")),
            FnArg::Typed(pt) => match &*pt.pat {
                Pat::Ident(pi) => {
                    names.push(pi.ident.clone());
                    types.push((*pt.ty).clone());
                }
                other => {
                    return Err(syn::Error::new_spanned(
                        other,
                        "server function arguments must be simple identifiers (`name: Type`)",
                    ))
                }
            },
        }
    }
    let args_ident = format_ident!("__ChyServerFnArgs_{}", ident);
    let handler_ident = format_ident!("__chy_server_fn_handler_{}", ident);
    let attrs = &func.attrs;
    let sig = &func.sig;
    let ui = quote!(::chyabrung::ui);
    let serde_path = LitStr::new("::chyabrung::ui::__private::serde", proc_macro2::Span::call_site());

    Ok(quote! {
        #[doc(hidden)]
        #[allow(non_camel_case_types)]
        #[derive(#ui::__private::serde::Serialize, #ui::__private::serde::Deserialize)]
        #[serde(crate = #serde_path)]
        #vis struct #args_ident {
            #(pub #names: #types,)*
        }

        #[cfg(not(target_arch = "wasm32"))]
        #func

        #[cfg(target_arch = "wasm32")]
        #(#attrs)*
        #vis #sig {
            #ui::server_fn::call(#name, &#args_ident { #(#names,)* }).await
        }

        #[cfg(not(target_arch = "wasm32"))]
        #[doc(hidden)]
        #[allow(non_snake_case)]
        fn #handler_ident(body: #ui::__private::Bytes) -> #ui::server_fn::HandlerFuture {
            ::std::boxed::Box::pin(async move {
                let args: #args_ident = #ui::server_fn::decode_args(&body)?;
                let out = #ident(#(args.#names),*).await;
                #ui::server_fn::encode_result(out)
            })
        }

        #[cfg(not(target_arch = "wasm32"))]
        #ui::__private::inventory::submit! {
            #ui::server_fn::ServerFnEntry::new(#name, #handler_ident)
        }
    })
}
