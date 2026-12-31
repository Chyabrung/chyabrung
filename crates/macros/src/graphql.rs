//! `#[graphql::object]`, `#[graphql::input]`, `#[graphql::choices]`,
//! `#[graphql::subscription]`, `#[graphql::fields]` and `#[model(graphql)]`.

use crate::model::derived;
use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote, ToTokens};
use syn::{parse_quote, Attribute, DeriveInput, Error, FnArg, Ident, ImplItem, Item, ItemImpl, Pat, ReturnType, Type};

const LIB: &str = "::chyabrung::graphql::lib";

/// Arguments that come from the request, not from the query.
const FROM_REQUEST: &[&str] =
    &["Auth", "Session", "State", "Db", "Extension", "Cookies", "Headers", "Tenant", "TenantDb", "UrlFor", "CsrfToken"];

fn last_name(ty: &Type) -> Option<(String, Option<&Type>)> {
    let Type::Path(p) = ty else { return None };
    let seg = p.path.segments.last()?;
    let inner = match &seg.arguments {
        syn::PathArguments::AngleBracketed(a) => a.args.iter().find_map(|a| match a {
            syn::GenericArgument::Type(t) => Some(t),
            _ => None,
        }),
        _ => None,
    };
    Some((seg.ident.to_string(), inner))
}

fn from_request(ty: &Type) -> bool {
    match last_name(ty) {
        Some((name, Some(inner))) if name == "Option" => from_request(inner),
        Some((name, _)) => FROM_REQUEST.contains(&name.as_str()),
        None => false,
    }
}

fn returns_result(out: &ReturnType) -> bool {
    matches!(out, ReturnType::Type(_, ty) if last_name(ty).is_some_and(|(n, _)| n == "Result"))
}

/// Read `Auth<User>` and the like from the request, and check inputs that
/// have `#[validate]` rules, before the body runs.
fn prepare(item: &mut ItemImpl) -> syn::Result<()> {
    for f in &mut item.items {
        let ImplItem::Fn(f) = f else { continue };
        let result = returns_result(&f.sig.output);
        let mut start = TokenStream::new();
        let mut checks = TokenStream::new();
        let mut ctx: Option<Ident> = None;
        if f.sig.receiver().is_none() {
            return Err(Error::new_spanned(&f.sig.ident, format!("`{0}` needs `&self` first: `async fn {0}(&self, ...)`", f.sig.ident)));
        }
        let mut inputs = syn::punctuated::Punctuated::new();
        for mut arg in std::mem::take(&mut f.sig.inputs) {
            let FnArg::Typed(typed) = &mut arg else {
                inputs.push(arg);
                continue;
            };
            let marked = typed.attrs.iter().any(|a| a.path().is_ident("request"));
            typed.attrs.retain(|a| !a.path().is_ident("request"));
            if marked || from_request(&typed.ty) {
                if !result {
                    return Err(Error::new_spanned(
                        &f.sig.ident,
                        format!("`{}` reads the request, which can fail, so it must return `Result<...>`", f.sig.ident),
                    ));
                }
                let (pat, ty) = (&typed.pat, &typed.ty);
                start.extend(quote!(let #pat: #ty = ::chyabrung::graphql::extract(__ctx).await?;));
                continue;
            }
            match (&*typed.ty, &*typed.pat) {
                (Type::Reference(r), Pat::Ident(name)) if last_name(&r.elem).is_some_and(|(n, _)| n == "Context") => {
                    ctx = Some(name.ident.clone());
                }
                (Type::Reference(_), _) => {}
                (_, Pat::Ident(name)) => {
                    let name = &name.ident;
                    checks.extend(if result {
                        quote!((&::chyabrung::graphql::Check(&#name)).check().await?;)
                    } else {
                        quote!(::chyabrung::graphql::needs_result((&::chyabrung::graphql::Check(&#name)).rules());)
                    });
                }
                _ => {}
            }
            inputs.push(arg);
        }
        if !start.is_empty() {
            match &ctx {
                Some(name) => start = quote!(let __ctx = #name; #start),
                None => inputs.insert(1, parse_quote!(__ctx: &::chyabrung::graphql::lib::Context<'_>)),
            }
        }
        f.sig.inputs = inputs;
        if !start.is_empty() || !checks.is_empty() {
            let body = &f.block.stmts;
            let imports = (!checks.is_empty()).then(|| {
                quote! {
                    #[allow(unused_imports)]
                    use ::chyabrung::graphql::{CheckRules as _, NoCheck as _};
                }
            });
            f.block = parse_quote!({ #imports #start #checks #(#body)* });
        }
    }
    Ok(())
}

fn args(attr: &TokenStream) -> TokenStream {
    if attr.is_empty() {
        quote!(crate = #LIB)
    } else {
        quote!(crate = #LIB, #attr)
    }
}

fn add_derives(input: &mut DeriveInput, wanted: &[(&str, TokenStream)]) {
    let have = derived(&input.attrs);
    let missing: Vec<_> = wanted.iter().filter(|(n, _)| !have.iter().any(|h| h == n)).collect();
    let serde = missing.iter().any(|(n, _)| *n == "Serialize" || *n == "Deserialize");
    let paths = missing.iter().map(|(_, p)| p);
    input.attrs.insert(0, parse_quote!(#[derive(#(#paths),*)]));
    let set = |a: &Attribute| a.path().is_ident("serde") && a.meta.to_token_stream().to_string().contains("crate");
    if serde && !input.attrs.iter().any(set) {
        input.attrs.push(parse_quote!(#[serde(crate = "::chyabrung::serde")]));
    }
}

fn derive(attr: TokenStream, mut input: DeriveInput, wanted: &[(&str, TokenStream)]) -> TokenStream {
    add_derives(&mut input, wanted);
    let args = args(&attr);
    input.attrs.push(parse_quote!(#[graphql(#args)]));
    input.into_token_stream()
}

pub fn object(attr: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    match syn::parse2::<Item>(item)? {
        Item::Impl(mut item) => {
            prepare(&mut item)?;
            let args = args(&attr);
            Ok(quote!(#[::chyabrung::graphql::lib::Object(#args)] #item))
        }
        Item::Struct(item) => {
            let input: DeriveInput = parse_quote!(#item);
            Ok(derive(attr, input, &[("SimpleObject", quote!(::chyabrung::graphql::lib::SimpleObject))]))
        }
        Item::Enum(e) => Err(Error::new_spanned(e.ident, "write `#[graphql::choices]` on an enum")),
        _ => Err(Error::new(Span::call_site(), "#[graphql::object] goes on a struct or an `impl` block")),
    }
}

pub fn input(attr: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    let input: DeriveInput = syn::parse2(item)?;
    if !matches!(input.data, syn::Data::Struct(_)) {
        return Err(Error::new_spanned(input.ident, "#[graphql::input] goes on a struct; on an enum write `#[graphql::choices]`"));
    }
    Ok(derive(
        attr,
        input,
        &[
            ("InputObject", quote!(::chyabrung::graphql::lib::InputObject)),
            ("Serialize", quote!(::chyabrung::serde::Serialize)),
            ("Deserialize", quote!(::chyabrung::serde::Deserialize)),
        ],
    ))
}

pub fn choices(attr: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    let input: DeriveInput = syn::parse2(item)?;
    if !matches!(input.data, syn::Data::Enum(_)) {
        return Err(Error::new_spanned(input.ident, "#[graphql::choices] goes on an enum"));
    }
    Ok(derive(
        attr,
        input,
        &[
            ("Enum", quote!(::chyabrung::graphql::lib::Enum)),
            ("Clone", quote!(::core::clone::Clone)),
            ("Copy", quote!(::core::marker::Copy)),
            ("PartialEq", quote!(::core::cmp::PartialEq)),
            ("Eq", quote!(::core::cmp::Eq)),
        ],
    ))
}

pub fn subscription(attr: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    let mut item: ItemImpl = syn::parse2(item)
        .map_err(|e| Error::new(e.span(), "#[graphql::subscription] goes on an `impl` block"))?;
    prepare(&mut item)?;
    for f in &mut item.items {
        let ImplItem::Fn(f) = f else { continue };
        let result = returns_result(&f.sig.output);
        let ReturnType::Type(_, out) = &mut f.sig.output else { continue };
        if !item_errors(out) {
            continue;
        }
        // Errors of a stream must be `Clone`, which the framework's are not.
        let body = &f.block;
        let convert = quote! {
            ::chyabrung::futures_util::StreamExt::map(__stream, |item| item.map_err(::chyabrung::graphql::lib::Error::from))
        };
        f.block = if result {
            parse_quote!({
                let __stream: ::chyabrung::Result<_> = async #body.await;
                let __stream = __stream?;
                ::core::result::Result::Ok(#convert)
            })
        } else {
            parse_quote!({
                let __stream = async #body.await;
                #convert
            })
        };
    }
    let args = args(&attr);
    Ok(quote!(#[::chyabrung::graphql::lib::Subscription(#args)] #item))
}

/// In `impl Stream<Item = Result<T>>`, name the error type of the library.
/// Whether there was one.
fn item_errors(out: &mut Type) -> bool {
    fn bounds(ty: &mut syn::TypeImplTrait) -> bool {
        let mut found = false;
        for bound in &mut ty.bounds {
            let syn::TypeParamBound::Trait(t) = bound else { continue };
            let Some(seg) = t.path.segments.last_mut() else { continue };
            let syn::PathArguments::AngleBracketed(a) = &mut seg.arguments else { continue };
            for arg in &mut a.args {
                let syn::GenericArgument::AssocType(item) = arg else { continue };
                let Type::Path(p) = &mut item.ty else { continue };
                let Some(seg) = p.path.segments.last_mut().filter(|s| s.ident == "Result") else { continue };
                let syn::PathArguments::AngleBracketed(a) = &mut seg.arguments else { continue };
                if a.args.len() == 1 {
                    a.args.push(parse_quote!(::chyabrung::graphql::lib::Error));
                    found = true;
                }
            }
        }
        found
    }
    match out {
        Type::ImplTrait(ty) => bounds(ty),
        Type::Path(p) => {
            let Some(seg) = p.path.segments.last_mut() else { return false };
            let syn::PathArguments::AngleBracketed(a) = &mut seg.arguments else { return false };
            match a.args.first_mut() {
                Some(syn::GenericArgument::Type(Type::ImplTrait(ty))) => bounds(ty),
                _ => false,
            }
        }
        _ => false,
    }
}

fn fields_type(model: &Ident) -> Ident {
    format_ident!("__{}GraphqlFields", model)
}

/// `#[graphql::fields] impl Post { ... }`: more fields for a model.
pub fn fields(attr: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    if !attr.is_empty() {
        return Err(Error::new_spanned(attr, "#[graphql::fields] takes no options"));
    }
    let mut item: ItemImpl =
        syn::parse2(item).map_err(|e| Error::new(e.span(), "#[graphql::fields] goes on `impl Model { ... }`"))?;
    let model = match &*item.self_ty {
        Type::Path(p) if p.path.get_ident().is_some() => p.path.require_ident()?.clone(),
        other => return Err(Error::new_spanned(other, "write the model's own name, in the file of the model")),
    };
    prepare(&mut item)?;
    let ty = fields_type(&model);
    *item.self_ty = parse_quote!(#ty);
    let args = args(&TokenStream::new());
    Ok(quote! {
        #[doc(hidden)]
        pub struct #ty(pub #model);

        impl ::core::ops::Deref for #ty {
            type Target = #model;
            fn deref(&self) -> &#model {
                &self.0
            }
        }

        const _: () = {
            const fn turned_on<T: ::chyabrung::graphql::HasFields>() {}
            turned_on::<#model>()
        };

        #[::chyabrung::graphql::lib::Object(#args)]
        #item
    })
}

/// A column or relation of a model, as `#[model(graphql)]` sees it.
pub struct Field {
    pub ident: Ident,
    pub ty: Type,
    pub docs: Vec<Attribute>,
    pub relation: bool,
}

/// The GraphQL type of `#[model(graphql)]`. The methods go on a wrapper, so
/// they do not clash with the model's own (`post.comments()`).
pub fn model(name: &Ident, fields: &[Field], extra: bool) -> TokenStream {
    let lib = quote!(::chyabrung::graphql::lib);
    let methods = fields.iter().map(|Field { ident, ty, docs, relation }| {
        if *relation {
            let field = ident.to_string();
            let field = field.trim_start_matches("r#");
            quote! {
                #(#docs)*
                async fn #ident(&self) -> ::chyabrung::Result<#ty> {
                    ::chyabrung::graphql::relation(&self.0, #field, |m: &mut #name| &mut m.#ident).await
                }
            }
        } else {
            quote! {
                #(#docs)*
                async fn #ident(&self) -> &#ty {
                    &self.0.#ident
                }
            }
        }
    });
    let ty = fields_type(name);
    let (extra, has) = if extra {
        (
            quote! {
                #[graphql(flatten)]
                async fn __graphql_fields(&self) -> #ty {
                    #ty(::core::clone::Clone::clone(&self.0))
                }
            },
            quote!(impl ::chyabrung::graphql::HasFields for #name {}),
        )
    } else {
        (quote!(), quote!())
    };
    let graphql_name = name.to_string();
    let args = args(&quote!(name = #graphql_name));
    quote! {
        #has

        const _: () = {
            pub struct Row(#name);

            #[#lib::Object(#args)]
            impl Row {
                #(#methods)*
                #extra
            }

            impl #lib::OutputType for #name {
                fn type_name() -> ::std::borrow::Cow<'static, str> {
                    <Row as #lib::OutputType>::type_name()
                }
                fn create_type_info(registry: &mut #lib::registry::Registry) -> ::std::string::String {
                    <Row as #lib::OutputType>::create_type_info(registry)
                }
                async fn resolve(
                    &self,
                    ctx: &#lib::ContextSelectionSet<'_>,
                    field: &#lib::Positioned<#lib::parser::types::Field>,
                ) -> #lib::ServerResult<#lib::Value> {
                    let row = Row(::core::clone::Clone::clone(self));
                    #lib::OutputType::resolve(&row, ctx, field).await
                }
            }
        };
    }
}
