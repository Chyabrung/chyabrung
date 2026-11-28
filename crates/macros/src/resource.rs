//! `#[resource(Model)]`: turn `pub struct PostResource;` into an API resource for `Post`.

use proc_macro2::TokenStream;
use quote::quote;
use syn::{parse2, Error, Fields, ItemStruct, Type};

pub fn expand(attr: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    let model: Type = parse2(attr.clone()).map_err(|_| {
        Error::new_spanned(&attr, "name the model this resource presents: #[resource(Post)]")
    })?;
    let item: ItemStruct = parse2(item)?;
    if !matches!(item.fields, Fields::Unit) {
        return Err(Error::new_spanned(
            &item.fields,
            "write the resource as a unit struct (`pub struct PostResource;`); #[resource] adds the model inside it",
        ));
    }
    if !item.generics.params.is_empty() {
        return Err(Error::new_spanned(&item.generics, "resources cannot have generic parameters"));
    }
    let attrs = &item.attrs;
    let vis = &item.vis;
    let name = &item.ident;

    Ok(quote! {
        #(#attrs)*
        #vis struct #name(pub #model);

        impl ::chyabrung::resource::ResourceModel for #name {
            type Model = #model;
            fn from_model(model: #model) -> Self {
                Self(model)
            }
        }

        /// `self.title` inside `to_array` reads the model's `title`.
        impl ::core::ops::Deref for #name {
            type Target = #model;
            fn deref(&self) -> &#model {
                &self.0
            }
        }

        impl ::core::convert::From<#model> for #name {
            fn from(model: #model) -> Self {
                Self(model)
            }
        }
    })
}
