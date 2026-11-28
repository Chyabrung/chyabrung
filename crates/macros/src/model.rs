use proc_macro2::TokenStream;
use quote::{quote, ToTokens};
use syn::meta::ParseNestedMeta;
use syn::{Data, DeriveInput, Fields, GenericArgument, LitStr, PathArguments, Type};

/// `UserProfile` -> `user_profile`.
pub fn snake(ident: &str) -> String {
    let mut s = String::new();
    for (i, c) in ident.chars().enumerate() {
        if c.is_uppercase() {
            if i > 0 {
                s.push('_');
            }
            s.extend(c.to_lowercase());
        } else {
            s.push(c);
        }
    }
    s
}

/// `UserProfile` -> `user_profiles`, `Category` -> `categories`.
pub fn table_name(ident: &str) -> String {
    pluralize(&snake(ident))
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

fn list(s: &str) -> Vec<String> {
    s.split(',').map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect()
}

/// `Vec<T>` / `Option<T>` / `Box<T>` / `T` -> (`T`, its last path segment).
fn related_type(ty: &Type) -> Option<(Type, String)> {
    if let Type::Path(p) = ty {
        let seg = p.path.segments.last()?;
        if matches!(seg.ident.to_string().as_str(), "Vec" | "Option" | "Box") {
            if let PathArguments::AngleBracketed(args) = &seg.arguments {
                if let Some(GenericArgument::Type(inner)) = args.args.first() {
                    return related_type(inner);
                }
            }
            return None;
        }
        return Some((ty.clone(), seg.ident.to_string()));
    }
    None
}

#[derive(Default)]
struct RelOpts {
    foreign_key: Option<String>,
    local_key: Option<String>,
    owner_key: Option<String>,
    pivot: Option<String>,
    foreign_pivot_key: Option<String>,
    related_pivot_key: Option<String>,
    name: Option<String>,
}

fn parse_rel_opts(m: &ParseNestedMeta) -> syn::Result<RelOpts> {
    let mut o = RelOpts::default();
    if m.input.peek(syn::token::Paren) {
        m.parse_nested_meta(|inner| {
            let v: LitStr = inner.value()?.parse()?;
            let v = Some(v.value());
            let key = inner.path.get_ident().map(|i| i.to_string()).unwrap_or_default();
            match key.as_str() {
                "foreign_key" => o.foreign_key = v,
                "local_key" => o.local_key = v,
                "owner_key" => o.owner_key = v,
                "pivot" => o.pivot = v,
                "foreign_pivot_key" => o.foreign_pivot_key = v,
                "related_pivot_key" => o.related_pivot_key = v,
                "name" => o.name = v,
                _ => {
                    return Err(inner.error(
                        "expected foreign_key, local_key, owner_key, pivot, foreign_pivot_key, related_pivot_key or name",
                    ))
                }
            }
            Ok(())
        })?;
    }
    Ok(o)
}

struct Relation {
    field: String,
    kind: String,
    related: Type,
    related_name: String,
    opts: RelOpts,
    span: proc_macro2::Span,
}

pub fn expand(input: DeriveInput) -> syn::Result<TokenStream> {
    let name = &input.ident;
    let self_snake = snake(&name.to_string());
    let mut table = table_name(&name.to_string());
    let mut pk: Option<String> = None;
    let mut timestamps = false;
    let mut soft_deletes = false;
    let mut hooks = false;
    let mut fillable: Vec<String> = Vec::new();
    let mut guarded: Vec<String> = Vec::new();
    let mut searchable: Vec<String> = Vec::new();
    let mut morph_name: Option<String> = None;
    let mut no_schema = false;
    for attr in input.attrs.iter().filter(|a| a.path().is_ident("model")) {
        attr.parse_nested_meta(|m| {
            let key = m.path.get_ident().map(|i| i.to_string()).unwrap_or_default();
            match key.as_str() {
                "table" => table = m.value()?.parse::<LitStr>()?.value(),
                "primary_key" => pk = Some(m.value()?.parse::<LitStr>()?.value()),
                "timestamps" => timestamps = true,
                "soft_deletes" => soft_deletes = true,
                "hooks" => hooks = true,
                "fillable" => fillable = list(&m.value()?.parse::<LitStr>()?.value()),
                "guarded" => guarded = list(&m.value()?.parse::<LitStr>()?.value()),
                "searchable" => searchable = list(&m.value()?.parse::<LitStr>()?.value()),
                "morph_name" => morph_name = Some(m.value()?.parse::<LitStr>()?.value()),
                "no_schema" => no_schema = true,
                _ => {
                    return Err(m.error(
                        "expected `table`, `primary_key`, `timestamps`, `soft_deletes`, `hooks`, `fillable`, `guarded`, `searchable`, `morph_name` or `no_schema`",
                    ))
                }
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
    let mut pk_ty = None;
    let mut relations: Vec<Relation> = Vec::new();
    for f in fields {
        let Some(ident) = &f.ident else { continue };
        let col = ident.to_string().trim_start_matches("r#").to_string();
        let mut skip = false;
        for attr in f.attrs.iter().filter(|a| a.path().is_ident("model")) {
            attr.parse_nested_meta(|m| {
                let key = m.path.get_ident().map(|i| i.to_string()).unwrap_or_default();
                match key.as_str() {
                    "primary_key" => pk = Some(col.clone()),
                    "skip" => skip = true,
                    "has_many" | "has_one" | "belongs_to" | "belongs_to_many" | "morph_many" | "morph_one" => {
                        let opts = parse_rel_opts(&m)?;
                        let (related, related_name) = related_type(&f.ty).ok_or_else(|| {
                            syn::Error::new_spanned(&f.ty, "relation fields must be `Vec<Model>`, `Option<Model>` or `Model`")
                        })?;
                        relations.push(Relation { field: col.clone(), kind: key, related, related_name, opts, span: m.path.get_ident().map(|i| i.span()).unwrap_or_else(proc_macro2::Span::call_site) });
                        skip = true;
                    }
                    _ => {
                        return Err(m.error(
                            "expected `primary_key`, `skip`, `has_many`, `has_one`, `belongs_to`, `belongs_to_many`, `morph_many` or `morph_one`",
                        ))
                    }
                }
                Ok(())
            })?;
        }
        if relations.last().map(|r| r.field == col).unwrap_or(false) {
            let has_default = f
                .attrs
                .iter()
                .filter(|a| a.path().is_ident("serde"))
                .any(|a| a.meta.to_token_stream().to_string().contains("default"));
            if !has_default {
                return Err(syn::Error::new_spanned(
                    ident,
                    format!("relation field `{col}` needs #[serde(default)] so the model loads when the relation isn't eager-loaded"),
                ));
            }
        }
        if !skip {
            columns.push(col.clone());
        }
        if pk.as_deref() == Some(col.as_str()) || (pk.is_none() && col == "id") {
            pk_field = Some(ident.clone());
            pk_ty = Some(f.ty.clone());
        }
    }
    if let Some(bad) = searchable.iter().find(|s| !columns.contains(s)) {
        return Err(syn::Error::new_spanned(name, format!("searchable column `{bad}` is not a field of {name}")));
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
    if !relations.is_empty() && !input.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(&input.generics, "relations are not supported on generic models"));
    }

    let db = quote!(::chyabrung::db);
    let mut defs = Vec::new();
    for r in &relations {
        let rt = &r.related;
        let field = &r.field;
        let related_snake = snake(&r.related_name);
        let lit = |s: &str| LitStr::new(s, r.span);
        let model = quote!(<#rt as #db::Model>);
        let (kind, foreign_key, local_key, related_key) = match r.kind.as_str() {
            "has_many" | "has_one" => {
                let k = if r.kind == "has_many" { quote!(#db::RelationKind::HasMany) } else { quote!(#db::RelationKind::HasOne) };
                let fk = lit(&r.opts.foreign_key.clone().unwrap_or_else(|| format!("{self_snake}_id")));
                let lk = lit(&r.opts.local_key.clone().unwrap_or_else(|| pk_name.clone()));
                (k, quote!(#fk), quote!(#lk), quote!(#model::PRIMARY_KEY))
            }
            "belongs_to" => {
                let fk = lit(&r.opts.foreign_key.clone().unwrap_or_else(|| format!("{field}_id")));
                let owner = match &r.opts.owner_key {
                    Some(o) => {
                        let o = lit(o);
                        quote!(#o)
                    }
                    None => quote!(#model::PRIMARY_KEY),
                };
                let lk = lit(&pk_name);
                (quote!(#db::RelationKind::BelongsTo), quote!(#fk), quote!(#lk), owner)
            }
            "belongs_to_many" => {
                let mut pair = [self_snake.clone(), related_snake.clone()];
                pair.sort();
                let pivot = lit(&r.opts.pivot.clone().unwrap_or_else(|| pair.join("_")));
                let fpk = lit(&r.opts.foreign_pivot_key.clone().unwrap_or_else(|| format!("{self_snake}_id")));
                let rpk = lit(&r.opts.related_pivot_key.clone().unwrap_or_else(|| format!("{related_snake}_id")));
                let lk = lit(&r.opts.local_key.clone().unwrap_or_else(|| pk_name.clone()));
                (
                    quote!(#db::RelationKind::BelongsToMany { pivot: #pivot, foreign_pivot_key: #fpk, related_pivot_key: #rpk }),
                    quote!(#fpk),
                    quote!(#lk),
                    quote!(#model::PRIMARY_KEY),
                )
            }
            _ => {
                let Some(n) = &r.opts.name else {
                    return Err(syn::Error::new(r.span, "morph relations need a name: #[model(morph_many(name = \"commentable\"))]"));
                };
                let nl = lit(n);
                let k = if r.kind == "morph_many" {
                    quote!(#db::RelationKind::MorphMany { name: #nl })
                } else {
                    quote!(#db::RelationKind::MorphOne { name: #nl })
                };
                let fk = lit(&format!("{n}_id"));
                let lk = lit(&r.opts.local_key.clone().unwrap_or_else(|| pk_name.clone()));
                (k, quote!(#fk), quote!(#lk), quote!(#model::PRIMARY_KEY))
            }
        };
        defs.push(quote! {
            #db::RelationDef {
                name: #field,
                kind: #kind,
                related_table: #model::TABLE,
                related_key: #related_key,
                foreign_key: #foreign_key,
                local_key: #local_key,
                related_soft_deletes: #model::SOFT_DELETES,
                related_morph: #model::MORPH_NAME,
                related_relations: #model::relations,
                normalize: #db::relation::normalize::<#rt>,
            }
        });
    }
    let n = defs.len();
    let relations_fn = if defs.is_empty() {
        quote!()
    } else {
        quote! {
            fn relations() -> &'static [#db::RelationDef] {
                static RELATIONS: [#db::RelationDef; #n] = [#(#defs),*];
                &RELATIONS
            }
        }
    };
    let morph = morph_name.map(|m| quote!(const MORPH_NAME: &'static str = #m;));
    let (impl_g, ty_g, where_c) = input.generics.split_for_impl();
    let hooks_impl = if hooks {
        quote!()
    } else {
        quote!(impl #impl_g #db::ModelHooks for #name #ty_g #where_c {})
    };
    // OpenAPI schema, unless turned off or `#[derive(Validate)]` (seen through
    // its `#[validate]` field rules) already emits one.
    let schema_impl = if no_schema || crate::openapi::has_validate_rules(&input) {
        quote!()
    } else {
        crate::openapi::derive_schema(&input, crate::openapi::Side::Output, |_| quote!())?
    };
    // In handlers: `post: Post` loads the post named by the URL (`{post}` or
    // `{id}`, 404 if missing), and a model returned from a handler answers as JSON.
    // A model that is also an input type (`#[validate]` rules) is read from the
    // request body instead, so it gets no URL binding.
    let web_impl = match (&pk_ty, input.generics.params.is_empty()) {
        (Some(key_ty), true) => {
            let binding = if crate::openapi::has_validate_rules(&input) {
                quote!()
            } else {
                let key_probe = crate::openapi::probe(key_ty);
                quote! {
                    impl ::chyabrung::FromRequestParts for #name {
                        async fn from_request_parts(
                            parts: &mut ::chyabrung::http::request::Parts,
                        ) -> ::chyabrung::Result<Self> {
                            let raw = #db::web::route_key(parts, #self_snake)?;
                            let key: #key_ty = ::std::str::FromStr::from_str(raw)
                                .map_err(|_| #db::web::not_found(<Self as #db::Model>::TABLE, raw))?;
                            <Self as #db::Model>::find(key).await
                        }
                    }

                    impl ::chyabrung::openapi::DescribeArg for #name {
                        fn describe_arg(d: ::chyabrung::openapi::RouteDoc, _method: &str) -> ::chyabrung::openapi::RouteDoc {
                            d.path_param(#key_probe)
                        }
                    }
                }
            };
            quote! {
                #binding

                impl ::chyabrung::JsonResponse for #name {}

                impl ::chyabrung::IntoResponse for #name {
                    fn into_response(self) -> ::chyabrung::Response {
                        ::chyabrung::IntoResponse::into_response(::chyabrung::Json(self))
                    }
                }
            }
        }
        _ => quote!(),
    };
    Ok(quote! {
        #web_impl

        impl #impl_g #db::Model for #name #ty_g #where_c {
            const TABLE: &'static str = #table;
            const PRIMARY_KEY: &'static str = #pk_name;
            const TIMESTAMPS: bool = #timestamps;
            const SOFT_DELETES: bool = #soft_deletes;
            const FILLABLE: &'static [&'static str] = &[#(#fillable),*];
            const GUARDED: &'static [&'static str] = &[#(#guarded),*];
            const SEARCHABLE: &'static [&'static str] = &[#(#searchable),*];
            #morph
            fn columns() -> &'static [&'static str] {
                &[#(#columns),*]
            }
            fn primary_key_value(&self) -> #db::Value {
                #pk_value
            }
            #relations_fn
        }
        #hooks_impl
        #schema_impl
    })
}
