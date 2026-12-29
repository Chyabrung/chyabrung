use proc_macro2::TokenStream;
use quote::quote;
use syn::{Data, DeriveInput, Expr, Fields, Lit, LitStr};

#[derive(Default)]
struct Rules {
    required: bool,
    email: bool,
    url: bool,
    nested: bool,
    min: Option<(TokenStream, String)>,
    max: Option<(TokenStream, String)>,
    regex: Option<LitStr>,
    custom: Vec<syn::Path>,
    message: Option<LitStr>,
}

fn number(expr: &Expr) -> syn::Result<(TokenStream, String)> {
    match expr {
        Expr::Lit(l) => match &l.lit {
            Lit::Int(i) => Ok((quote!((#i as f64)), i.base10_digits().to_string())),
            Lit::Float(f) => Ok((quote!((#f as f64)), f.base10_digits().to_string())),
            _ => Err(syn::Error::new_spanned(expr, "expected a number")),
        },
        Expr::Unary(u) => {
            let (_, s) = number(&u.expr)?;
            Ok((quote!((#expr as f64)), format!("-{s}")))
        }
        _ => Err(syn::Error::new_spanned(expr, "expected a number literal")),
    }
}

/// Statements turning validation rules into schema constraints on `s`.
fn schema_rules(r: &Rules) -> TokenStream {
    let oa = quote!(::chyabrung::openapi);
    let mut out = Vec::new();
    if r.min.is_some() || r.max.is_some() {
        let opt = |v: &Option<(TokenStream, String)>| match v {
            Some((n, _)) => quote!(::core::option::Option::Some(#n)),
            None => quote!(::core::option::Option::None),
        };
        let (min, max) = (opt(&r.min), opt(&r.max));
        out.push(quote!(let s = #oa::constrain(s, #min, #max);));
    }
    let mut set = |k: &str, v: TokenStream| out.push(quote!(let s = #oa::annotate(s, #k, ::chyabrung::serde_json::json!(#v));));
    if r.email {
        set("format", quote!("email"));
    }
    if r.url {
        set("format", quote!("uri"));
    }
    if let Some(re) = &r.regex {
        set("pattern", quote!(#re));
    }
    quote!(#(#out)*)
}

fn parse_rules(field: &syn::Field) -> syn::Result<Rules> {
    let mut r = Rules::default();
    for attr in field.attrs.iter().filter(|a| a.path().is_ident("validate")) {
        attr.parse_nested_meta(|meta| {
            let p = &meta.path;
            if p.is_ident("required") {
                r.required = true;
            } else if p.is_ident("email") {
                r.email = true;
            } else if p.is_ident("url") {
                r.url = true;
            } else if p.is_ident("nested") {
                r.nested = true;
            } else if p.is_ident("min") {
                r.min = Some(number(&meta.value()?.parse::<Expr>()?)?);
            } else if p.is_ident("max") {
                r.max = Some(number(&meta.value()?.parse::<Expr>()?)?);
            } else if p.is_ident("length") {
                meta.parse_nested_meta(|inner| {
                    if inner.path.is_ident("min") {
                        r.min = Some(number(&inner.value()?.parse::<Expr>()?)?);
                    } else if inner.path.is_ident("max") {
                        r.max = Some(number(&inner.value()?.parse::<Expr>()?)?);
                    } else {
                        return Err(inner.error("expected `min` or `max`"));
                    }
                    Ok(())
                })?;
            } else if p.is_ident("regex") {
                r.regex = Some(meta.value()?.parse()?);
            } else if p.is_ident("custom") {
                let s: LitStr = meta.value()?.parse()?;
                r.custom.push(s.parse()?);
            } else if p.is_ident("message") {
                r.message = Some(meta.value()?.parse()?);
            } else {
                return Err(meta.error(
                    "unknown validation rule; expected one of: required, email, url, min, max, length, regex, custom, nested, message",
                ));
            }
            Ok(())
        })?;
    }
    Ok(r)
}

/// `#[validate(authorize(PostPolicy::update, route("post")))]` on the struct:
/// the statements checking it, given `req`.
fn parse_authorize(input: &DeriveInput) -> syn::Result<Option<TokenStream>> {
    let mut found = None;
    for attr in input.attrs.iter().filter(|a| a.path().is_ident("validate")) {
        attr.parse_nested_meta(|meta| {
            if !meta.path.is_ident("authorize") {
                return Err(meta.error("expected `authorize(PostPolicy::update, route)`; other rules go on the fields"));
            }
            if found.is_some() {
                return Err(meta.error("only one `authorize` per input type"));
            }
            let content;
            syn::parenthesized!(content in meta.input);
            let ability: syn::Path = content.parse()?;
            let mut records = Vec::new();
            while !content.is_empty() {
                content.parse::<syn::Token![,]>()?;
                if content.is_empty() {
                    break;
                }
                let word: syn::Ident = content.parse()?;
                if word != "route" {
                    return Err(syn::Error::new(word.span(), "expected `route` or `route(\"post\")`, the record named by the URL"));
                }
                if content.peek(syn::token::Paren) {
                    let inner;
                    syn::parenthesized!(inner in content);
                    let name: LitStr = inner.parse()?;
                    records.push(quote!(::chyabrung::auth::policy::route_record(&parts, #name).await?));
                } else {
                    records.push(quote!(::chyabrung::auth::policy::route_argument(&mut parts).await?));
                }
            }
            let names: Vec<_> = (0..records.len()).map(|i| quote::format_ident!("record{i}")).collect();
            let args = if names.len() == 1 { quote!(#(&#names)*) } else { quote!((#(&#names),*)) };
            found = Some(quote! {
                #[allow(unused_mut)]
                let (mut parts, body) = req.into_parts();
                #(let #names = #records;)*
                ::chyabrung::auth::policy::authorize_input(&parts, #ability, #args).await?;
                let req = ::chyabrung::Request::from_parts(parts, body);
            });
            Ok(())
        })?;
    }
    if found.is_some() && !input.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(&input.generics, "`authorize` does not work on generic input types"));
    }
    Ok(found)
}

pub fn expand(input: DeriveInput) -> syn::Result<TokenStream> {
    let authorize = parse_authorize(&input)?;
    let name = &input.ident;
    let (impl_g, ty_g, where_c) = input.generics.split_for_impl();
    let fields = match &input.data {
        Data::Struct(s) => match &s.fields {
            Fields::Named(n) => &n.named,
            _ => return Err(syn::Error::new_spanned(name, "#[derive(Validate)] requires named fields")),
        },
        _ => return Err(syn::Error::new_spanned(name, "#[derive(Validate)] only supports structs")),
    };
    let v = quote!(::chyabrung::validation);
    let mut checks = Vec::new();
    for f in fields {
        let rules = parse_rules(f)?;
        let Some(ident) = &f.ident else { continue };
        let key = ident.to_string().trim_start_matches("r#").to_string();
        let label = key.replace('_', " ");
        let msg = |default: String| -> TokenStream {
            match &rules.message {
                Some(m) => quote!(::std::string::String::from(#m)),
                None => quote!(::std::string::String::from(#default)),
            }
        };
        if rules.required {
            let m = msg(format!("The {label} field is required."));
            checks.push(quote! {
                if !self.#ident.is_present() { errors.add(#key, #m); }
            });
        }
        if let Some((n, s)) = &rules.min {
            let m = match &rules.message {
                Some(m) => quote!(::std::string::String::from(#m)),
                None => {
                    let fmt = format!("The {label} field must be at least {s}{{}}.");
                    quote!(::std::format!(#fmt, self.#ident.unit()))
                }
            };
            checks.push(quote! {
                if let ::std::option::Option::Some(n) = self.#ident.measure() {
                    if n < #n { errors.add(#key, #m); }
                }
            });
        }
        if let Some((n, s)) = &rules.max {
            let m = match &rules.message {
                Some(m) => quote!(::std::string::String::from(#m)),
                None => {
                    let fmt = format!("The {label} field may not be greater than {s}{{}}.");
                    quote!(::std::format!(#fmt, self.#ident.unit()))
                }
            };
            checks.push(quote! {
                if let ::std::option::Option::Some(n) = self.#ident.measure() {
                    if n > #n { errors.add(#key, #m); }
                }
            });
        }
        if rules.email {
            let m = msg(format!("The {label} field must be a valid email address."));
            checks.push(quote! {
                if let ::std::option::Option::Some(s) = self.#ident.as_str_opt() {
                    if !s.is_empty() && !#v::rules::email(s) { errors.add(#key, #m); }
                }
            });
        }
        if rules.url {
            let m = msg(format!("The {label} field must be a valid URL."));
            checks.push(quote! {
                if let ::std::option::Option::Some(s) = self.#ident.as_str_opt() {
                    if !s.is_empty() && !#v::rules::url(s) { errors.add(#key, #m); }
                }
            });
        }
        if let Some(re) = &rules.regex {
            let m = msg(format!("The {label} field format is invalid."));
            checks.push(quote! {
                {
                    static RE: ::std::sync::OnceLock<::std::option::Option<#v::rules::RegexType>> =
                        ::std::sync::OnceLock::new();
                    if let ::std::option::Option::Some(s) = self.#ident.as_str_opt() {
                        if !s.is_empty() && !#v::rules::regex_match(&RE, #re, s) { errors.add(#key, #m); }
                    }
                }
            });
        }
        for c in &rules.custom {
            let over = rules.message.as_ref().map(|m| quote!(let e = ::std::string::String::from(#m);));
            checks.push(quote! {
                if let ::std::result::Result::Err(e) = #c(&self.#ident) {
                    #over
                    errors.add(#key, e);
                }
            });
        }
        if rules.nested {
            checks.push(quote! {
                if let ::std::result::Result::Err(e) = #v::Validate::validate(&self.#ident) {
                    errors.merge_nested(#key, e);
                }
            });
        }
    }
    // OpenAPI schema with the rules as constraints (so `ToSchema` and `Model`
    // step aside when a field has `#[validate]` rules).
    let schema_impl = {
        // The rules parsed without error above, so `unwrap_or_default` never hides one.
        crate::openapi::derive_schema(&input, crate::openapi::Side::Input, |f| {
            parse_rules(f).map(|r| schema_rules(&r)).unwrap_or_default()
        })?
    };
    // Input types work as handler arguments (`async fn store(input: PostRequest)`):
    // read from the query or body, validated, and described in the API docs.
    let input_impl = if input.generics.params.is_empty() {
        quote! {
            impl ::chyabrung::FromRequest<#v::ViaInput> for #name {
                async fn from_request(req: ::chyabrung::Request) -> ::chyabrung::Result<Self> {
                    #authorize
                    #v::read_input::<Self>(req).await
                }
            }

            impl ::chyabrung::openapi::DescribeArg for #name {
                fn describe_arg(d: ::chyabrung::openapi::RouteDoc, method: &str) -> ::chyabrung::openapi::RouteDoc {
                    let d = d.validated();
                    match method {
                        "GET" | "HEAD" | "DELETE" | "OPTIONS" => d.query(<Self as ::chyabrung::openapi::ToSchema>::schema),
                        _ => d.body("application/json", ::core::option::Option::Some(<Self as ::chyabrung::openapi::ToSchema>::schema)),
                    }
                }
            }
        }
    } else {
        quote!()
    };
    Ok(quote! {
        #schema_impl
        #input_impl

        impl #impl_g #v::Validate for #name #ty_g #where_c {
            #[allow(unused_imports)]
            fn validate(&self) -> ::std::result::Result<(), #v::ValidationErrors> {
                use #v::rules::{AsStrOpt as _, Measure as _, Presence as _};
                let mut errors = #v::ValidationErrors::new();
                #(#checks)*
                errors.into_result()
            }
        }
    })
}
