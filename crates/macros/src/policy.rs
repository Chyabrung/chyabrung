//! `#[policy]`: an `impl` block whose functions say who may do what.
//!
//! Each function becomes a value (`PostPolicy::update`) that
//! `user.authorize(PostPolicy::update, &post)` checks. The value also derefs
//! to a function pointer, so tests can call `PostPolicy::update(&user, &post)`.
//! `before` runs first in both cases.

use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote, ToTokens};
use syn::{FnArg, GenericArgument, ImplItem, ItemImpl, Lifetime, PathArguments, ReturnType, Type, Visibility};

/// The user argument: `&User` or, for functions that also answer for guests, `Option<&User>`.
struct UserArg {
    ty: Type,
    guests: bool,
}

fn user_arg(arg: Option<&FnArg>, sig: &syn::Signature) -> syn::Result<UserArg> {
    let hint = "the first argument of a policy function is the user: `user: &User` (or `user: Option<&User>` to also answer for guests)";
    match arg {
        Some(FnArg::Receiver(r)) => Err(syn::Error::new_spanned(r, format!("policy functions take no `self`; {hint}"))),
        Some(FnArg::Typed(t)) => match &*t.ty {
            Type::Reference(r) if r.mutability.is_none() => Ok(UserArg { ty: (*r.elem).clone(), guests: false }),
            other => match option_ref(other) {
                Some(ty) => Ok(UserArg { ty, guests: true }),
                None => Err(syn::Error::new_spanned(other, hint)),
            },
        },
        None => Err(syn::Error::new_spanned(&sig.ident, hint)),
    }
}

/// `Option<&T>` -> `T`.
fn option_ref(ty: &Type) -> Option<Type> {
    let Type::Path(p) = ty else { return None };
    let seg = p.path.segments.last().filter(|s| s.ident == "Option")?;
    let PathArguments::AngleBracketed(args) = &seg.arguments else { return None };
    match args.args.first()? {
        GenericArgument::Type(Type::Reference(r)) if r.mutability.is_none() => Some((*r.elem).clone()),
        _ => None,
    }
}

/// Write `'a` on every reference without a lifetime.
fn add_lifetime(ty: &mut Type) {
    match ty {
        Type::Reference(r) => {
            r.lifetime.get_or_insert_with(|| Lifetime::new("'a", Span::call_site()));
            add_lifetime(&mut r.elem);
        }
        Type::Tuple(t) => t.elems.iter_mut().for_each(add_lifetime),
        Type::Slice(s) => add_lifetime(&mut s.elem),
        Type::Array(a) => add_lifetime(&mut a.elem),
        Type::Paren(p) => add_lifetime(&mut p.elem),
        Type::Group(g) => add_lifetime(&mut g.elem),
        Type::Path(p) => {
            for seg in &mut p.path.segments {
                if let PathArguments::AngleBracketed(args) = &mut seg.arguments {
                    for a in &mut args.args {
                        if let GenericArgument::Type(t) = a {
                            add_lifetime(t);
                        }
                    }
                }
            }
        }
        _ => {}
    }
}

pub fn expand(attr: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    if !attr.is_empty() {
        return Err(syn::Error::new_spanned(attr, "`#[policy]` takes no options"));
    }
    let mut imp: ItemImpl = syn::parse2(item)?;
    if let Some((_, path, _)) = &imp.trait_ {
        return Err(syn::Error::new_spanned(path, "`#[policy]` goes on an inherent `impl PostPolicy { ... }` block"));
    }
    if !imp.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(&imp.generics, "`#[policy]` does not support generic policies"));
    }
    let self_ty = imp.self_ty.clone();
    let ty_name = match &*self_ty {
        Type::Path(p) => p.path.segments.last().map(|s| s.ident.to_string()).unwrap_or_default(),
        _ => String::new(),
    };
    let p = quote!(::chyabrung::auth::policy);

    let mut user_ty: Option<Type> = None;
    let mut before_args = None;
    for item in &imp.items {
        let ImplItem::Fn(f) = item else { continue };
        let user = user_arg(f.sig.inputs.first(), &f.sig)?;
        match &user_ty {
            Some(first) if first.to_token_stream().to_string() != user.ty.to_token_stream().to_string() => {
                return Err(syn::Error::new_spanned(
                    &user.ty,
                    format!("every function of a policy checks the same type, here `{}`; write another policy for this one", first.to_token_stream()),
                ));
            }
            Some(_) => {}
            None => user_ty = Some(user.ty),
        }
        if f.sig.ident == "before" {
            if f.sig.asyncness.is_some() || user.guests || f.sig.inputs.len() > 2 {
                return Err(syn::Error::new_spanned(
                    &f.sig,
                    "write it as `fn before(user: &User) -> Option<bool>` or `fn before(user: &User, ability: &str) -> Option<bool>`",
                ));
            }
            before_args = Some(f.sig.inputs.len());
        }
    }

    let mut values = Vec::new();
    let mut added: Vec<ImplItem> = Vec::new();
    for item in &mut imp.items {
        let ImplItem::Fn(f) = item else { continue };
        if f.sig.ident == "before" {
            continue;
        }
        if !f.sig.generics.params.is_empty() {
            return Err(syn::Error::new_spanned(&f.sig.generics, "policy functions cannot be generic"));
        }
        let ReturnType::Type(_, answer) = f.sig.output.clone() else {
            return Err(syn::Error::new_spanned(&f.sig, "a policy function answers with `-> bool` or `-> Access`"));
        };
        let UserArg { ty: user_ty, guests } = user_arg(f.sig.inputs.first(), &f.sig)?;
        let mut types = Vec::new();
        for arg in f.sig.inputs.iter().skip(1) {
            let FnArg::Typed(t) = arg else { continue };
            let mut ty = (*t.ty).clone();
            add_lifetime(&mut ty);
            types.push(ty);
        }
        let names: Vec<_> = (0..types.len()).map(|i| format_ident!("arg{i}")).collect();

        let name = f.sig.ident.clone();
        let plain = name.to_string().trim_start_matches("r#").to_string();
        let body = format_ident!("__chy_{plain}");
        let run = format_ident!("__chy_run_{plain}");
        let value = format_ident!("__chy_{ty_name}_{plain}");
        let docs: Vec<_> = f.attrs.iter().filter(|a| a.path().is_ident("doc")).cloned().collect();
        f.sig.ident = body.clone();
        f.vis = Visibility::Inherited;
        f.attrs.push(syn::parse_quote!(#[doc(hidden)]));

        let is_async = f.sig.asyncness.is_some();
        let user_param = if guests { quote!(::core::option::Option<&'a #user_ty>) } else { quote!(&'a #user_ty) };
        let output = if is_async {
            quote!(::chyabrung::futures_util::future::BoxFuture<'a, #answer>)
        } else {
            quote!(#answer)
        };
        let before = before_args.map(|n| {
            let ability = (n == 2).then(|| quote!(, #plain));
            let call = quote!(<#self_ty>::before(user #ability));
            let found = if guests { quote!(user.and_then(|user| #call)) } else { call };
            let decided = quote!(<#answer as #p::PolicyAnswer>::decided(allowed));
            let decided = if is_async {
                quote!(::std::boxed::Box::pin(::core::future::ready(#decided)))
            } else {
                decided
            };
            quote! {
                if let ::core::option::Option::Some(allowed) = #found {
                    return #decided;
                }
            }
        });
        let call = quote!(<#self_ty>::#body(user #(, #names)*));
        let call = if is_async { quote!(::std::boxed::Box::pin(#call)) } else { call };
        added.push(syn::parse2(quote! {
            #[doc(hidden)]
            fn #run<'a>(user: #user_param #(, #names: #types)*) -> #output {
                #before
                #call
            }
        })?);
        let pointer = quote!(for<'a> fn(#user_param #(, #types)*) -> #output);
        added.push(syn::parse2(quote! {
            #(#docs)*
            #[allow(non_upper_case_globals)]
            pub const #name: #value<#pointer> = #value(<#self_ty>::#run);
        })?);

        let (args_ty, args_pat) = match types.len() {
            1 => (quote!(#(#types)*), quote!(#(#names)*)),
            _ => (quote!((#(#types),*)), quote!((#(#names),*))),
        };
        let guest_check = (!guests).then(|| {
            quote! {
                let ::core::option::Option::Some(user) = user else {
                    return ::std::boxed::Box::pin(::core::future::ready(::core::result::Result::Ok(false.into())));
                };
            }
        });
        let answer = quote!((self.0)(user #(, #names)*));
        let answer = if is_async {
            quote! {
                let answer = #answer;
                ::std::boxed::Box::pin(async move { #p::PolicyAnswer::into_access(answer.await) })
            }
        } else {
            quote!(::std::boxed::Box::pin(::core::future::ready(#p::PolicyAnswer::into_access(#answer))))
        };
        values.push(quote! {
            #[doc(hidden)]
            #[allow(non_camel_case_types)]
            #[derive(Clone, Copy)]
            pub struct #value<F>(F);

            impl<F> ::core::ops::Deref for #value<F> {
                type Target = F;
                fn deref(&self) -> &F {
                    &self.0
                }
            }

            impl #p::Ability<#user_ty> for #value<#pointer> {
                type Args<'a> = #args_ty;
                #[allow(unused_parens)]
                fn check<'u, 'a: 'u>(
                    self,
                    user: ::core::option::Option<&'u #user_ty>,
                    #args_pat: Self::Args<'a>,
                ) -> ::chyabrung::futures_util::future::BoxFuture<'u, ::chyabrung::Result<#p::Access>> {
                    #guest_check
                    #answer
                }
            }
        });
    }
    if values.is_empty() {
        return Err(syn::Error::new_spanned(&self_ty, "this policy has no functions; add e.g. `pub fn update(user: &User, post: &Post) -> bool`"));
    }
    imp.items.extend(added);
    Ok(quote! {
        #imp
        #(#values)*
    })
}
