//! `#[live]`: pages whose views call Rust functions.

use proc_macro2::TokenStream;
use quote::{format_ident, quote, ToTokens};
use syn::{parse_quote, Error, Fields, FnArg, ImplItem, ImplItemFn, Item, ItemImpl, ItemStruct, Result};

pub fn expand(attr: TokenStream, item: TokenStream) -> Result<TokenStream> {
    if !attr.is_empty() {
        return Err(Error::new_spanned(attr, "`#[live]` takes no options"));
    }
    match syn::parse2(item)? {
        Item::Struct(s) => page(s),
        Item::Impl(i) => actions(i),
        other => Err(Error::new_spanned(other, "`#[live]` goes on a struct and on its `impl` block")),
    }
}

/// The struct: what it needs to travel with the page, and a value with its
/// name for `route.live("/path", Name)`.
fn page(mut s: ItemStruct) -> Result<TokenStream> {
    if !s.generics.params.is_empty() {
        return Err(Error::new_spanned(&s.generics, "a live page cannot be generic"));
    }
    match &s.fields {
        Fields::Named(_) => {}
        Fields::Unit => {
            s.fields = Fields::Named(parse_quote!({}));
            s.semi_token = None;
        }
        Fields::Unnamed(f) => return Err(Error::new_spanned(f, "a live page needs named fields: `struct Page { title: String }`")),
    }
    let have = crate::model::derived(&s.attrs);
    let mut serde = false;
    for (name, path) in [
        ("Default", quote!(::core::default::Default)),
        ("Serialize", quote!(::chyabrung::serde::Serialize)),
        ("Deserialize", quote!(::chyabrung::serde::Deserialize)),
    ] {
        if !have.iter().any(|h| h == name) {
            serde |= name != "Default";
            s.attrs.insert(0, parse_quote!(#[derive(#path)]));
        }
    }
    if serde {
        s.attrs.push(parse_quote!(#[serde(crate = "::chyabrung::serde")]));
    }
    // A page opened before a field was added still works after the update.
    let has_default = s.attrs.iter().any(|a| a.path().is_ident("serde") && a.meta.to_token_stream().to_string().contains("default"));
    if !has_default {
        s.attrs.push(parse_quote!(#[serde(default)]));
    }
    let (vis, name) = (&s.vis, &s.ident);
    Ok(quote! {
        #s

        #[doc(hidden)]
        #[allow(non_upper_case_globals)]
        #vis const #name: ::chyabrung::live::LivePage<#name> = ::chyabrung::live::LivePage::new();
    })
}

/// `self.add(a, b).await`, with the arguments read first.
fn call(f: &ImplItemFn) -> TokenStream {
    let name = &f.sig.ident;
    let mut reads = Vec::new();
    let mut names = Vec::new();
    for (i, arg) in f.sig.inputs.iter().enumerate() {
        let FnArg::Typed(arg) = arg else { continue };
        let (ty, var) = (&arg.ty, format_ident!("arg{i}"));
        reads.push(quote!(let #var: #ty = (&::chyabrung::live::Arg::<#ty>::new()).take(&mut args, parts).await?;));
        names.push(var);
    }
    let wait = f.sig.asyncness.map(|_| quote!(.await));
    quote! {
        #(#reads)*
        args.finish()?;
        let result = self.#name(#(#names),*)#wait;
    }
}

fn actions(mut i: ItemImpl) -> Result<TokenStream> {
    if let Some((_, path, _)) = &i.trait_ {
        return Err(Error::new_spanned(path, "`#[live]` goes on a plain `impl Page { ... }` block"));
    }
    if !i.generics.params.is_empty() {
        return Err(Error::new_spanned(&i.generics, "a live page cannot be generic"));
    }
    let mut mount = quote!(::core::result::Result::Ok(::chyabrung::live::Outcome::Stay));
    let mut render = None;
    let mut names = Vec::new();
    let mut arms = Vec::new();
    for item in &mut i.items {
        let ImplItem::Fn(f) = item else { continue };
        let name = f.sig.ident.to_string();
        if f.sig.asyncness.is_none() && name != "render" && name != "mount" {
            continue; // a helper
        }
        if !f.sig.generics.params.is_empty() {
            return Err(Error::new_spanned(&f.sig.generics, "the functions of a live page cannot be generic"));
        }
        if !f.sig.receiver().is_some_and(|r| r.reference.is_some()) {
            let me = if name == "render" { "&self" } else { "&mut self" };
            return Err(Error::new_spanned(&f.sig, format!("`{name}` needs `{me}` as its first argument")));
        }
        let call = call(f);
        let outcome = quote!(#call ::chyabrung::live::IntoOutcome::into_outcome(result));
        match name.as_str() {
            "render" => {
                if let Some(m) = f.sig.receiver().and_then(|r| r.mutability) {
                    return Err(Error::new_spanned(m, "`render` only shows the page, so it takes `&self`; change fields in an action or in `mount`"));
                }
                render = Some(quote!(#call ::chyabrung::live::IntoView::into_view(result)));
            }
            "mount" => mount = outcome,
            _ => {
                arms.push(quote!(#name => { #outcome }));
                names.push(name);
            }
        }
        // Only views call them, which the compiler cannot see.
        f.attrs.push(parse_quote!(#[allow(dead_code, clippy::unused_async)]));
    }
    let Some(render) = render else {
        return Err(Error::new_spanned(
            &i.self_ty,
            "a live page needs a `render`:\n\n    async fn render(&self) -> View {\n        view(\"page\", ())\n    }",
        ));
    };
    let ty = &i.self_ty;
    let future = |out: TokenStream| quote!(::chyabrung::futures_util::future::BoxFuture<'a, ::chyabrung::Result<#out>>);
    let (outcome, view) = (future(quote!(::chyabrung::live::Outcome)), future(quote!(::chyabrung::View)));
    let parts = quote!(::chyabrung::http::request::Parts);
    Ok(quote! {
        #i

        #[allow(unused_mut, unused_variables, clippy::needless_borrow, clippy::let_unit_value)]
        const _: () = {
            use ::chyabrung::live::{FromCallArg as _, FromRequestArg as _};

            impl ::chyabrung::live::Live for #ty {
                const ACTIONS: &'static [&'static str] = &[#(#names),*];

                fn __mount<'a>(&'a mut self, parts: &'a mut #parts) -> #outcome {
                    ::std::boxed::Box::pin(async move {
                        let mut args = ::chyabrung::live::Args::default();
                        #mount
                    })
                }

                fn __call<'a>(&'a mut self, mut args: ::chyabrung::live::Args, parts: &'a mut #parts) -> #outcome {
                    ::std::boxed::Box::pin(async move {
                        let action = args.action().to_string();
                        match action.as_str() {
                            #(#arms)*
                            _ => ::core::result::Result::Err(args.unknown()),
                        }
                    })
                }

                fn __render<'a>(&'a self, parts: &'a mut #parts) -> #view {
                    ::std::boxed::Box::pin(async move {
                        let mut args = ::chyabrung::live::Args::default();
                        #render
                    })
                }
            }
        };
    })
}
