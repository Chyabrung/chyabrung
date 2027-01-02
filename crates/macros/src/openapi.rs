//! OpenAPI support for the macros: route docs read from handler signatures,
//! and `ToSchema` impls for `#[derive(ToSchema / Validate)]` and `#[model]`.

use proc_macro2::TokenStream;
use quote::quote;
use syn::{Attribute, Data, DeriveInput, Fields, FnArg, GenericArgument, Ident, PathArguments, ReturnType, Signature, Type};

// ---- type helpers ------------------------------------------------------------

/// The last path segment of a type and its first generic type argument.
fn seg(ty: &Type) -> Option<(&Ident, Option<&Type>)> {
    let ty = match ty {
        Type::Paren(p) => &*p.elem,
        Type::Group(g) => &*g.elem,
        t => t,
    };
    let Type::Path(p) = ty else { return None };
    let last = p.path.segments.last()?;
    let arg = match &last.arguments {
        PathArguments::AngleBracketed(a) => a.args.iter().find_map(|g| match g {
            GenericArgument::Type(t) => Some(t),
            _ => None,
        }),
        _ => None,
    };
    Some((&last.ident, arg))
}

fn is(ty: &Type, name: &str) -> bool {
    seg(ty).is_some_and(|(i, _)| i == name)
}

/// `{ ... probe ... }`: the schema of `ty`, or "any JSON" when it has none.
pub fn probe(ty: &Type) -> TokenStream {
    quote! {
        |c: &mut ::chyabrung::openapi::Components| -> ::chyabrung::serde_json::Value {
            #[allow(unused_imports)]
            use ::chyabrung::openapi::__private::{Probe, ViaFallback as _, ViaToSchema as _};
            (&&Probe::<#ty>(::core::marker::PhantomData)).chy_schema(c)
        }
    }
}

fn probe_value(ty: &Type) -> TokenStream {
    quote! {{
        #[allow(unused_imports)]
        use ::chyabrung::openapi::__private::{Probe, ViaFallback as _, ViaToSchema as _};
        (&&Probe::<#ty>(::core::marker::PhantomData)).chy_schema(c)
    }}
}

const SCALARS: &[&str] = &[
    "i8", "i16", "i32", "i64", "isize", "u8", "u16", "u32", "u64", "usize", "f32", "f64", "bool", "char", "String", "Uuid",
];

/// A single value, or an `Option` of one.
fn is_scalar(ty: &Type) -> bool {
    seg(ty).is_some_and(|(ident, inner)| match inner {
        Some(t) if ident == "Option" => is_scalar(t),
        _ => SCALARS.contains(&ident.to_string().as_str()),
    })
}

/// Doc comment lines of an item.
pub fn doc_lines(attrs: &[Attribute]) -> Vec<String> {
    attrs
        .iter()
        .filter(|a| a.path().is_ident("doc"))
        .filter_map(|a| match &a.meta {
            syn::Meta::NameValue(nv) => match &nv.value {
                syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(s), .. }) => Some(s.value()),
                _ => None,
            },
            _ => None,
        })
        .map(|l| l.strip_prefix(' ').unwrap_or(&l).trim_end().to_string())
        .collect()
}

/// (summary, description) from doc comment lines.
fn summary_description(lines: &[String]) -> (String, String) {
    let text = lines.join("\n");
    let text = text.trim();
    match text.split_once("\n\n") {
        Some((first, rest)) => (first.replace('\n', " "), rest.trim().to_string()),
        None => (text.replace('\n', " "), String::new()),
    }
}

// ---- route docs ----------------------------------------------------------------

/// A `RouteDoc` expression for a handler, read from its signature and doc
/// comment. It uses a `method: &str` variable in scope (the HTTP method the
/// handler is routed with), which decides `201` for creates and `204` for deletes.
pub fn route_doc(sig: &Signature, attrs: &[Attribute], tag: Option<String>, operation_id: String) -> TokenStream {
    let mut calls = Vec::new();
    let (summary, description) = summary_description(&doc_lines(attrs));
    if !summary.is_empty() {
        calls.push(quote!(.summary(#summary)));
    }
    if !description.is_empty() {
        calls.push(quote!(.description(#description)));
    }
    if let Some(t) = &tag {
        calls.push(quote!(.tag(#t)));
    }
    calls.push(quote!(.operation_id(#operation_id)));

    let mut has_body = false;
    // Arguments without a wrapper (`input: PostRequest`, `post: Post`) describe themselves.
    let mut arg_docs = Vec::new();
    for arg in &sig.inputs {
        let FnArg::Typed(pt) = arg else { continue };
        let ty = &*pt.ty;
        let Some((ident, inner)) = seg(ty) else { continue };
        match (ident.to_string().as_str(), inner) {
            ("Json", Some(t)) => {
                let p = probe(t);
                calls.push(quote!(.body("application/json", ::core::option::Option::Some(#p))));
                has_body = true;
            }
            ("Form", Some(t)) => {
                let p = probe(t);
                calls.push(quote!(.body("application/x-www-form-urlencoded", ::core::option::Option::Some(#p))));
                has_body = true;
            }
            ("Multipart", _) => {
                calls.push(quote!(.body("multipart/form-data", ::core::option::Option::None)));
                has_body = true;
            }
            ("Query", Some(t)) => {
                let p = probe(t);
                calls.push(quote!(.query(#p)));
            }
            // Path parameters are documented in order; their names come from the route path.
            ("Path", Some(t)) => match t {
                Type::Tuple(tup) => {
                    for e in &tup.elems {
                        let p = probe(e);
                        calls.push(quote!(.path_param(#p)));
                    }
                }
                t if is_scalar(t) => {
                    let p = probe(t);
                    calls.push(quote!(.path_param(#p)));
                }
                _ => {}
            },
            ("Auth", _) => calls.push(quote!(.auth())),
            _ => arg_docs.push(quote! {
                let d = (&&ArgProbe::<#ty>(::core::marker::PhantomData)).chy_arg(d, method);
            }),
        }
    }

    let response = response_doc(&sig.output, has_body);
    quote!({
        #[allow(unused_imports)]
        use ::chyabrung::openapi::__private::{
            ArgProbe, ResponseProbe, ViaDescribeArg as _, ViaNoArgDoc as _, ViaNoResponseSchema as _, ViaResponseSchema as _,
        };
        let d = ::chyabrung::openapi::RouteDoc::default() #(#calls)*;
        #(#arg_docs)*
        #response
    })
}

/// Statements ending in the `RouteDoc` with its response added (uses `d` and `method`).
fn response_doc(output: &ReturnType, has_body: bool) -> TokenStream {
    let done = quote!(d);
    let ReturnType::Type(_, ty) = output else { return done };
    let mut ty = &**ty;
    if let Some((i, Some(inner))) = seg(ty) {
        if i == "Result" {
            ty = inner;
        }
    }
    let (with_status, body) = match ty {
        Type::Tuple(t) => {
            let with_status = t.elems.iter().any(|e| is(e, "StatusCode"));
            (with_status, t.elems.iter().find(|e| !is(e, "StatusCode")).cloned())
        }
        t if is(t, "StatusCode") => {
            return quote! {
                let code: u16 = if method == "DELETE" { 204 } else { 200 };
                d.response(code, "", ::core::option::Option::None)
            };
        }
        t if is(t, "NoContent") => return quote!(d.response(204, "", ::core::option::Option::None)),
        t if is(t, "Created") => {
            let Some((_, Some(inner))) = seg(t) else { return done };
            let p = probe(inner);
            return quote!(d.response(201, "application/json", ::core::option::Option::Some(#p)));
        }
        t => (false, Some(t.clone())),
    };
    // A `(StatusCode, body)` answer to a POST with a body is a create: `201`.
    let code = quote!(let code: u16 = if #with_status && #has_body && method == "POST" { 201 } else { 200 };);
    let Some(body) = body else { return done };
    if let Some((i, inner)) = seg(&body) {
        match (i.to_string().as_str(), inner) {
            ("Json", Some(t)) => {
                let p = probe(t);
                return quote!(#code d.response(code, "application/json", ::core::option::Option::Some(#p)));
            }
            ("Html", _) => return quote!(#code d.response(code, "text/html", ::core::option::Option::None)),
            ("String", _) => {
                return quote!(#code d.response(code, "text/plain", ::core::option::Option::Some(
                    |_: &mut ::chyabrung::openapi::Components| ::chyabrung::serde_json::json!({"type": "string"})
                )))
            }
            _ => {}
        }
    }
    if matches!(&body, Type::Reference(r) if is(&r.elem, "str")) {
        return quote!(#code d.response(code, "text/plain", ::core::option::Option::Some(
            |_: &mut ::chyabrung::openapi::Components| ::chyabrung::serde_json::json!({"type": "string"})
        )));
    }
    // `impl IntoResponse` and the like can't be named: no schema.
    if matches!(&body, Type::ImplTrait(_) | Type::Infer(_)) {
        return quote!(#code d.response(code, "", ::core::option::Option::None));
    }
    // Any other type: JSON with its schema when it has one (`Post`, `Vec<Post>`, `Page<Post>`).
    quote! {
        #code
        match (&&ResponseProbe::<#body>(::core::marker::PhantomData)).chy_response() {
            ::core::option::Option::Some(schema) => d.response(code, "application/json", ::core::option::Option::Some(schema)),
            ::core::option::Option::None => d.response(code, "", ::core::option::Option::None),
        }
    }
}

// ---- ToSchema derive -----------------------------------------------------------

/// Which side of serde the schema describes.
#[derive(Clone, Copy, PartialEq)]
pub enum Side {
    /// Incoming data (`#[derive(Validate)]`): `skip_deserializing` fields are hidden.
    Input,
    /// Outgoing data (`#[model]`, `#[derive(ToSchema)]`): `skip_serializing` fields are hidden.
    Output,
}

/// `rename = ".."`, or `rename(serialize = "..", deserialize = "..")`.
#[derive(Default)]
struct Names {
    ser: Option<String>,
    de: Option<String>,
}

impl Names {
    fn on(&self, side: Side) -> Option<&str> {
        if side == Side::Output { self.ser.as_deref() } else { self.de.as_deref() }
    }
}

/// What JSON calls a field: written (`Output`) or read (`Input`).
pub fn json_name(container: &[Attribute], field: &syn::Field, side: Side) -> String {
    let raw = field.ident.as_ref().map(ToString::to_string).unwrap_or_default();
    name_on(&serde_attrs(container), &serde_attrs(&field.attrs), raw.trim_start_matches("r#"), side)
}

fn name_on(container: &SerdeAttrs, own: &SerdeAttrs, raw: &str, side: Side) -> String {
    own.rename.on(side).map_or_else(|| apply_rename_all(raw, container.rename_all.on(side)), str::to_string)
}

#[derive(Default)]
struct SerdeAttrs {
    rename: Names,
    rename_all: Names,
    skip_ser: bool,
    skip_ser_if: bool,
    skip_de: bool,
    default: bool,
    flatten: bool,
}

/// Whether serde leaves the field out of the JSON (a password hash).
pub fn hidden_in_json(attrs: &[Attribute]) -> bool {
    serde_attrs(attrs).skip_ser
}

/// Whether JSON leaves a field out that can still be read: `Some(true)` when
/// it always does, `Some(false)` when it depends on the value.
pub fn missing_in_json(attrs: &[Attribute]) -> Option<bool> {
    let s = serde_attrs(attrs);
    ((s.skip_ser || s.skip_ser_if) && !s.skip_de).then_some(s.skip_ser)
}

fn serde_attrs(attrs: &[Attribute]) -> SerdeAttrs {
    let mut s = SerdeAttrs::default();
    for a in attrs.iter().filter(|a| a.path().is_ident("serde")) {
        let _ = a.parse_nested_meta(|m| {
            let key = m.path.get_ident().map(|i| i.to_string()).unwrap_or_default();
            match key.as_str() {
                "rename" | "rename_all" => {
                    let names = if key == "rename" { &mut s.rename } else { &mut s.rename_all };
                    if let Ok(v) = m.value() {
                        let name = v.parse::<syn::LitStr>()?.value();
                        *names = Names { ser: Some(name.clone()), de: Some(name) };
                    } else {
                        m.parse_nested_meta(|i| {
                            let name = i.value()?.parse::<syn::LitStr>()?.value();
                            if i.path.is_ident("serialize") {
                                names.ser = Some(name);
                            } else {
                                names.de = Some(name);
                            }
                            Ok(())
                        })?;
                    }
                }
                "skip" => {
                    s.skip_ser = true;
                    s.skip_de = true;
                }
                "skip_serializing" => s.skip_ser = true,
                "skip_serializing_if" => {
                    s.skip_ser_if = true;
                    if let Ok(v) = m.value() {
                        let _ = v.parse::<syn::LitStr>();
                    }
                }
                "skip_deserializing" => s.skip_de = true,
                "default" => {
                    s.default = true;
                    if let Ok(v) = m.value() {
                        let _ = v.parse::<syn::LitStr>();
                    }
                }
                "flatten" => s.flatten = true,
                _ => {
                    // Consume `key = value` / `key(...)` we do not care about.
                    if let Ok(v) = m.value() {
                        let _ = v.parse::<syn::Expr>();
                    } else {
                        let _ = m.parse_nested_meta(|i| {
                            if let Ok(v) = i.value() {
                                let _ = v.parse::<syn::Expr>();
                            }
                            Ok(())
                        });
                    }
                }
            }
            Ok(())
        });
    }
    s
}

/// Every capital letter starts a word, as in serde: `HTTPError` is `h_t_t_p_error`.
fn words(name: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    for c in name.chars() {
        if c == '_' || c == '-' {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
        } else {
            if c.is_uppercase() && !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            cur.extend(c.to_lowercase());
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn cap(w: &str) -> String {
    let mut c = w.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

fn apply_rename_all(name: &str, rule: Option<&str>) -> String {
    let w = words(name);
    match rule {
        Some("lowercase") => name.to_lowercase(),
        Some("UPPERCASE") => name.to_uppercase(),
        Some("snake_case") => w.join("_"),
        Some("SCREAMING_SNAKE_CASE") => w.join("_").to_uppercase(),
        Some("kebab-case") => w.join("-"),
        Some("SCREAMING-KEBAB-CASE") => w.join("-").to_uppercase(),
        Some("camelCase") => w.iter().enumerate().map(|(i, x)| if i == 0 { x.clone() } else { cap(x) }).collect(),
        Some("PascalCase") => w.iter().map(|x| cap(x)).collect(),
        _ => name.to_string(),
    }
}

/// `impl ToSchema for #ty`. `extra(field)` returns statements that may
/// rewrite the field's schema `s` (validation constraints).
pub fn derive_schema(input: &DeriveInput, side: Side, extra: impl Fn(&syn::Field) -> TokenStream) -> syn::Result<TokenStream> {
    let ident = &input.ident;
    let name = ident.to_string();
    let (impl_g, ty_g, where_c) = input.generics.split_for_impl();
    let container = serde_attrs(&input.attrs);
    let (summary, description) = summary_description(&doc_lines(&input.attrs));
    let doc = [summary, description].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n\n");
    let set_doc = (!doc.is_empty()).then(|| quote!(schema["description"] = ::chyabrung::serde_json::json!(#doc);));
    let generic = !input.generics.params.is_empty();

    let body = match &input.data {
        Data::Struct(s) => {
            let Fields::Named(named) = &s.fields else {
                return Ok(quote! {
                    impl #impl_g ::chyabrung::openapi::ToSchema for #ident #ty_g #where_c {
                        fn schema(_: &mut ::chyabrung::openapi::Components) -> ::chyabrung::serde_json::Value {
                            ::chyabrung::serde_json::json!({})
                        }
                    }
                });
            };
            let mut props = Vec::new();
            for f in &named.named {
                let a = serde_attrs(&f.attrs);
                if (side == Side::Output && a.skip_ser) || (side == Side::Input && a.skip_de) || a.flatten {
                    continue;
                }
                let Some(fi) = &f.ident else { continue };
                let raw = fi.to_string().trim_start_matches("r#").to_string();
                let key = name_on(&container, &a, &raw, side);
                let optional = is(&f.ty, "Option") || (side == Side::Input && (a.default || container.default));
                let fty = &f.ty;
                let value = probe_value(fty);
                let (fsum, fdesc) = summary_description(&doc_lines(&f.attrs));
                let fdoc = [fsum, fdesc].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n\n");
                let describe = (!fdoc.is_empty()).then(|| {
                    quote!(let s = ::chyabrung::openapi::annotate(s, "description", ::chyabrung::serde_json::json!(#fdoc));)
                });
                let extra = extra(f);
                let required = (!optional).then(|| quote!(required.push(::chyabrung::serde_json::json!(#key));));
                props.push(quote! {
                    {
                        let s: ::chyabrung::serde_json::Value = #value;
                        #extra
                        #describe
                        properties.insert(::std::string::String::from(#key), s);
                        #required
                    }
                });
            }
            quote! {
                let mut properties = ::chyabrung::serde_json::Map::new();
                let mut required: ::std::vec::Vec<::chyabrung::serde_json::Value> = ::std::vec::Vec::new();
                #(#props)*
                let mut schema = ::chyabrung::serde_json::json!({ "type": "object", "properties": properties });
                if !required.is_empty() {
                    schema["required"] = ::chyabrung::serde_json::Value::Array(required);
                }
                #set_doc
                schema
            }
        }
        Data::Enum(e) => {
            let mut names = Vec::new();
            for v in &e.variants {
                if !matches!(v.fields, Fields::Unit) {
                    return Err(syn::Error::new_spanned(
                        v,
                        "`ToSchema` supports enums with unit variants only (they become a string enum); implement `ToSchema` by hand for others",
                    ));
                }
                let a = serde_attrs(&v.attrs);
                if a.skip_ser && a.skip_de {
                    continue;
                }
                names.push(name_on(&container, &a, &v.ident.to_string(), side));
            }
            quote! {
                let mut schema = ::chyabrung::serde_json::json!({ "type": "string", "enum": [#(#names),*] });
                #set_doc
                schema
            }
        }
        Data::Union(_) => return Err(syn::Error::new_spanned(ident, "`ToSchema` does not support unions")),
    };

    let schema_fn = if generic {
        quote!({ let c = components; #body })
    } else {
        quote!(components.named(#name, |c| { #body }))
    };
    Ok(quote! {
        impl #impl_g ::chyabrung::openapi::ToSchema for #ident #ty_g #where_c {
            #[allow(unused_mut, unused_variables)]
            fn schema(components: &mut ::chyabrung::openapi::Components) -> ::chyabrung::serde_json::Value {
                #schema_fn
            }
        }
    })
}

/// Whether any field carries `#[validate(...)]`: then `#[derive(Validate)]`
/// is present and emits the `ToSchema` impl (derives cannot see each other,
/// but they all see helper attributes).
pub fn has_validate_rules(input: &DeriveInput) -> bool {
    match &input.data {
        Data::Struct(s) => s.fields.iter().any(|f| f.attrs.iter().any(|a| a.path().is_ident("validate"))),
        _ => false,
    }
}
