use proc_macro2::TokenStream;
use quote::quote;
use syn::{Data, DeriveInput, Fields, LitStr};

/// `UserProfile` -> `user_profiles`, `Category` -> `categories`.
pub fn table_name(ident: &str) -> String {
    let mut snake = String::new();
    for (i, c) in ident.chars().enumerate() {
        if c.is_uppercase() {
            if i > 0 {
                snake.push('_');
            }
            snake.extend(c.to_lowercase());
        } else {
            snake.push(c);
        }
    }
    pluralize(&snake)
}

fn pluralize(s: &str) -> String {
    if s.ends_with('y') && !s.ends_with("ay") && !s.ends_with("ey") && !s.ends_with("oy") && !s.ends_with("uy") {
        format!("{}ies", &s[..s.len() - 1])
    } else if s.ends_with('s') || s.ends_with('x') || s.ends_with("ch") || s.ends_with("sh") {
        format!("{s}es")
    } else {
        format!("{s}s")
    }
}

pub fn expand(input: DeriveInput) -> syn::Result<TokenStream> {
    let name = &input.ident;
    let mut table = table_name(&name.to_string());
    let mut pk: Option<String> = None;
    let mut timestamps = false;
    let mut soft_deletes = false;
    for attr in input.attrs.iter().filter(|a| a.path().is_ident("model")) {
        attr.parse_nested_meta(|m| {
            if m.path.is_ident("table") {
                table = m.value()?.parse::<LitStr>()?.value();
            } else if m.path.is_ident("primary_key") {
                pk = Some(m.value()?.parse::<LitStr>()?.value());
            } else if m.path.is_ident("timestamps") {
                timestamps = true;
            } else if m.path.is_ident("soft_deletes") {
                soft_deletes = true;
            } else {
                return Err(m.error("expected `table`, `primary_key`, `timestamps` or `soft_deletes`"));
            }
            Ok(())
        })?;
    }
    let fields = match &input.data {
        Data::Struct(s) => match &s.fields {
            Fields::Named(n) => &n.named,
            _ => return Err(syn::Error::new_spanned(name, "#[derive(Model)] requires named fields")),
        },
        _ => return Err(syn::Error::new_spanned(name, "#[derive(Model)] only supports structs")),
    };
    let mut columns = Vec::new();
    let mut pk_field = None;
    for f in fields {
        let Some(ident) = &f.ident else { continue };
        let col = ident.to_string().trim_start_matches("r#").to_string();
        let mut skip = false;
        for attr in f.attrs.iter().filter(|a| a.path().is_ident("model")) {
            attr.parse_nested_meta(|m| {
                if m.path.is_ident("primary_key") {
                    pk = Some(col.clone());
                } else if m.path.is_ident("skip") {
                    skip = true;
                } else {
                    return Err(m.error("expected `primary_key` or `skip`"));
                }
                Ok(())
            })?;
        }
        if !skip {
            columns.push(col.clone());
        }
        if pk.as_deref() == Some(col.as_str()) || (pk.is_none() && col == "id") {
            pk_field = Some(ident.clone());
        }
    }
    let pk_name = pk.unwrap_or_else(|| "id".to_string());
    let pk_value = match &pk_field {
        Some(f) => quote!(::chyabrung::db::Value::from(::std::clone::Clone::clone(&self.#f))),
        None => {
            return Err(syn::Error::new_spanned(
                name,
                format!("no primary key field `{pk_name}`; add `#[model(primary_key)]` to a field"),
            ))
        }
    };
    let (impl_g, ty_g, where_c) = input.generics.split_for_impl();
    Ok(quote! {
        impl #impl_g ::chyabrung::db::Model for #name #ty_g #where_c {
            const TABLE: &'static str = #table;
            const PRIMARY_KEY: &'static str = #pk_name;
            const TIMESTAMPS: bool = #timestamps;
            const SOFT_DELETES: bool = #soft_deletes;
            fn columns() -> &'static [&'static str] {
                &[#(#columns),*]
            }
            fn primary_key_value(&self) -> ::chyabrung::db::Value {
                #pk_value
            }
        }
    })
}
