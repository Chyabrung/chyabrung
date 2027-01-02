//! `#[model]`: a struct that is a database table.
//!
//! ```ignore
//! #[model]
//! pub struct Post {
//!     pub id: i64,
//!     pub user_id: i64,
//!     pub title: String,
//!     pub created_at: Option<String>,
//!     pub updated_at: Option<String>,
//!
//!     #[belongs_to]
//!     pub author: Option<User>,
//!     #[has_many]
//!     pub comments: Vec<Comment>,
//! }
//! ```
//!
//! The struct gets `Debug`, `Clone`, `Serialize` and `Deserialize`, relation
//! fields get `#[serde(default)]`, and each relation becomes a method returning
//! a query (`post.comments()`, `post.author()`).

use proc_macro2::{Span, TokenStream};
use quote::{quote, ToTokens};
use syn::meta::ParseNestedMeta;
use syn::{
    parse_quote, Attribute, Data, DeriveInput, Expr, ExprArray, ExprLit, Fields, GenericArgument, Ident, Lit, LitStr,
    Meta, PathArguments, Type, Visibility,
};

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

const RELATION_KINDS: &[&str] = &["has_many", "has_one", "belongs_to", "belongs_to_many", "morph_many", "morph_one", "morph_to"];

/// Whether `field` is filled by a query for one of these relations, like
/// `posts_count` by `with_count` and `posts_sum_price` by `with_sum`.
fn is_aggregate<'a>(field: &str, mut relations: impl Iterator<Item = &'a Ident>) -> bool {
    relations.any(|relation| {
        let relation = relation.to_string();
        let Some(rest) = field.strip_prefix(relation.trim_start_matches("r#")).and_then(|r| r.strip_prefix('_')) else { return false };
        matches!(rest, "count" | "exists") || ["sum_", "avg_", "min_", "max_"].iter().any(|f| rest.starts_with(f))
    })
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

/// `#[has_many]` or `#[has_many(foreign_key = "author_id")]`.
fn parse_rel_opts(attr: &Attribute) -> syn::Result<RelOpts> {
    let mut o = RelOpts::default();
    if matches!(attr.meta, Meta::Path(_)) {
        return Ok(o);
    }
    attr.parse_nested_meta(|inner| {
        let v = Some(inner.value()?.parse::<LitStr>()?.value());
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
    Ok(o)
}

struct Relation {
    field: Ident,
    vis: Visibility,
    kind: String,
    related: Type,
    related_name: String,
    opts: RelOpts,
    span: Span,
}

/// Options on the struct: `#[model(table = "people", fillable = ["name"])]`.
#[derive(Default)]
struct ModelOpts {
    table: Option<String>,
    primary_key: Option<String>,
    hooks: bool,
    fillable: Vec<String>,
    guarded: Vec<String>,
    searchable: Vec<String>,
    morph_name: Option<String>,
    no_schema: bool,
    /// `graphql`, and whether `#[graphql::fields]` adds more fields.
    graphql: Option<bool>,
}

/// `["title", "body"]`.
fn string_list(m: &ParseNestedMeta) -> syn::Result<Vec<String>> {
    let arr: ExprArray = m.value()?.parse()?;
    arr.elems
        .iter()
        .map(|e| match e {
            Expr::Lit(ExprLit { lit: Lit::Str(s), .. }) => Ok(s.value()),
            other => Err(syn::Error::new_spanned(other, "expected a column name in quotes, e.g. [\"title\", \"body\"]")),
        })
        .collect()
}

fn parse_model_opts(attr: TokenStream) -> syn::Result<ModelOpts> {
    let mut o = ModelOpts::default();
    let parser = syn::meta::parser(|m| {
        let key = m.path.get_ident().map(|i| i.to_string()).unwrap_or_default();
        match key.as_str() {
            "table" => o.table = Some(m.value()?.parse::<LitStr>()?.value()),
            "primary_key" => o.primary_key = Some(m.value()?.parse::<LitStr>()?.value()),
            "hooks" => o.hooks = true,
            "fillable" => o.fillable = string_list(&m)?,
            "guarded" => o.guarded = string_list(&m)?,
            "searchable" => o.searchable = string_list(&m)?,
            "morph_name" => o.morph_name = Some(m.value()?.parse::<LitStr>()?.value()),
            "no_schema" => o.no_schema = true,
            "graphql" => {
                let mut fields = false;
                if m.input.peek(syn::token::Paren) {
                    m.parse_nested_meta(|inner| {
                        if !inner.path.is_ident("fields") {
                            return Err(inner.error("write `graphql` or `graphql(fields)`"));
                        }
                        fields = true;
                        Ok(())
                    })?;
                }
                o.graphql = Some(fields);
            }
            "timestamps" => return Err(m.error("not needed: `created_at` and `updated_at` fields turn timestamps on")),
            "soft_deletes" => return Err(m.error("not needed: a `deleted_at` field turns soft deletes on")),
            _ => {
                const OPTIONS: &[&str] = &["table", "primary_key", "hooks", "fillable", "guarded", "searchable", "morph_name", "no_schema", "graphql"];
                let hint = closest(&key, OPTIONS).map(|c| format!("did you mean `{c}`? ")).unwrap_or_default();
                return Err(m.error(format!("unknown option `{key}`; {hint}(options: {})", OPTIONS.join(", "))));
            }
        }
        Ok(())
    });
    syn::parse::Parser::parse2(parser, attr)?;
    Ok(o)
}

/// The closest of `options` to `word`, when it is close enough to be a typo.
fn closest<'a>(word: &str, options: &[&'a str]) -> Option<&'a str> {
    let distance = |a: &str, b: &str| -> usize {
        let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
        let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
        for (i, row) in d.iter_mut().enumerate() {
            row[0] = i;
        }
        d[0] = (0..=b.len()).collect();
        for i in 1..=a.len() {
            for j in 1..=b.len() {
                let cost = usize::from(a[i - 1] != b[j - 1]);
                d[i][j] = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(d[i - 1][j - 1] + cost);
                if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                    d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
                }
            }
        }
        d[a.len()][b.len()]
    };
    options
        .iter()
        .map(|o| (distance(word, o), *o))
        .filter(|(d, o)| *d <= (o.len().max(word.len()) / 3).max(1))
        .min()
        .map(|(_, o)| o)
}

fn has_serde_default(attrs: &[Attribute]) -> bool {
    attrs.iter().filter(|a| a.path().is_ident("serde")).any(|a| a.meta.to_token_stream().to_string().contains("default"))
}

/// The traits already named in `#[derive(...)]` (by last path segment).
pub fn derived(attrs: &[Attribute]) -> Vec<String> {
    let mut out = Vec::new();
    for a in attrs.iter().filter(|a| a.path().is_ident("derive")) {
        let _ = a.parse_nested_meta(|m| {
            if let Some(seg) = m.path.segments.last() {
                out.push(seg.ident.to_string());
            }
            Ok(())
        });
    }
    out
}

pub fn expand(attr: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    let opts = parse_model_opts(attr)?;
    let mut input: DeriveInput = syn::parse2(item)?;
    let name = input.ident.clone();
    let self_snake = snake(&name.to_string());
    let table = opts.table.clone().unwrap_or_else(|| table_name(&name.to_string()));
    let mut pk = opts.primary_key.clone();

    let fields = match &mut input.data {
        Data::Struct(s) => match &mut s.fields {
            Fields::Named(n) => &mut n.named,
            _ => return Err(syn::Error::new_spanned(&name, "#[model] needs a struct with named fields")),
        },
        _ => return Err(syn::Error::new_spanned(&name, "#[model] goes on a struct")),
    };

    // Field attributes: relations, `#[primary_key]` and `#[not_column]`.
    let mut relations: Vec<Relation> = Vec::new();
    let mut not_columns: Vec<Ident> = Vec::new();
    let mut morph_tos: Vec<(String, Ident, Visibility, Span)> = Vec::new();
    for f in fields.iter_mut() {
        let Some(ident) = f.ident.clone() else { continue };
        let mut keep = Vec::new();
        for attr in std::mem::take(&mut f.attrs) {
            let key = attr.path().get_ident().map(|i| i.to_string()).unwrap_or_default();
            let on_type_column = key == "morph_to" && ident.to_string().ends_with("_type");
            if key == "morph_to" && !on_type_column && matches!(attr.meta, Meta::Path(_)) {
                return Err(syn::Error::new_spanned(
                    &attr,
                    "#[morph_to] goes on the `<name>_type` field, e.g. `commentable_type`; on a field like `post: Option<Post>`, write #[morph_to(name = \"commentable\")]",
                ));
            }
            if RELATION_KINDS.contains(&key.as_str()) && !on_type_column {
                if relations.iter().any(|r| r.field == ident) {
                    return Err(syn::Error::new_spanned(&attr, "a field can be only one relation"));
                }
                let (related, related_name) = related_type(&f.ty).ok_or_else(|| {
                    syn::Error::new_spanned(&f.ty, "a relation field is `Vec<Model>` (many) or `Option<Model>` (one)")
                })?;
                let span = attr.path().get_ident().map(Ident::span).unwrap_or_else(Span::call_site);
                let opts = parse_rel_opts(&attr)?;
                relations.push(Relation { field: ident.clone(), vis: f.vis.clone(), kind: key, related, related_name, opts, span });
            } else if key == "primary_key" {
                pk = Some(ident.to_string().trim_start_matches("r#").to_string());
            } else if key == "not_column" {
                not_columns.push(ident.clone());
            } else if key == "morph_to" {
                let col = ident.to_string();
                let span = attr.path().get_ident().map(Ident::span).unwrap_or_else(Span::call_site);
                morph_tos.push((col.trim_end_matches("_type").to_string(), ident.clone(), f.vis.clone(), span));
            } else {
                keep.push(attr);
            }
        }
        f.attrs = keep;
    }

    // Columns are the other fields. `posts_count` next to a `posts` relation is
    // filled by `with_count`, so it is not a column either.
    //
    // A column has the name that serde reads, which `rename` may change. JSON
    // may write another one: `renamed` holds both.
    let mut renamed: Vec<(String, String)> = Vec::new();
    let mut columns: Vec<String> = Vec::new();
    let mut column_fields: Vec<(String, Ident, Type)> = Vec::new();
    for f in fields.iter_mut() {
        let Some(ident) = f.ident.clone() else { continue };
        let col = ident.to_string().trim_start_matches("r#").to_string();
        let is_count = is_aggregate(&col, relations.iter().map(|r| &r.field));
        let read = crate::openapi::json_name(&input.attrs, f, crate::openapi::Side::Input);
        let written = crate::openapi::json_name(&input.attrs, f, crate::openapi::Side::Output);
        if relations.iter().any(|r| r.field == ident) || not_columns.contains(&ident) || is_count {
            if !has_serde_default(&f.attrs) {
                f.attrs.push(parse_quote!(#[serde(default)]));
            }
            // Loading fills it by the name of the field.
            if read != col {
                f.attrs.push(parse_quote!(#[serde(alias = #col)]));
            }
            if written != col {
                renamed.push((written, col));
            }
        } else {
            if written != read {
                renamed.push((written, read.clone()));
            }
            columns.push(read.clone());
            column_fields.push((read, ident, f.ty.clone()));
        }
    }
    // For GraphQL: the columns that JSON shows too, and the relations.
    let graphql_fields: Vec<crate::graphql::Field> = fields
        .iter()
        .filter_map(|f| {
            let ident = f.ident.clone()?;
            let relation = relations.iter().any(|r| r.field == ident);
            let shown = relation || column_fields.iter().any(|(_, i, _)| *i == ident);
            (shown && !crate::openapi::hidden_in_json(&f.attrs)).then(|| crate::graphql::Field {
                ident,
                ty: f.ty.clone(),
                docs: f.attrs.iter().filter(|a| a.path().is_ident("doc")).cloned().collect(),
                relation,
            })
        })
        .collect();
    let left_out: Vec<TokenStream> = column_fields
        .iter()
        .filter_map(|(col, ident, ty)| {
            let field = fields.iter().find(|f| f.ident.as_ref() == Some(ident))?;
            let hidden = crate::openapi::missing_in_json(&field.attrs)?;
            // A model that came back from JSON has lost its hidden text: do not save the blank.
            let keep = hidden && !quote!(#ty).to_string().contains("Option <");
            Some(quote! {
                let hidden = ::chyabrung::serde_json::to_value(&self.#ident)?;
                if !(#keep && (hidden == "" || hidden.as_array().is_some_and(|list| list.is_empty()))) {
                    row.insert(#col.into(), hidden);
                }
            })
        })
        .collect();
    // A loaded relation keeps the fields that JSON hides.
    let held = relations.iter().map(|r| {
        let (ident, rt) = (&r.field, &r.related);
        let field = ident.to_string().trim_start_matches("r#").to_string();
        let value = if matches!(r.kind.as_str(), "has_many" | "belongs_to_many" | "morph_many") {
            quote!(::chyabrung::serde_json::Value::Array(held))
        } else {
            quote!(held.remove(0))
        };
        quote! {
            #[allow(unused_mut)]
            let mut held = ::std::vec::Vec::new();
            for one in self.#ident.iter() {
                let one: &#rt = one;
                held.push(::chyabrung::db::Model::stored(one)?);
            }
            if !held.is_empty() {
                row.insert(#field.into(), #value);
            }
        }
    });
    let names = (!renamed.is_empty()).then(|| {
        let (written, read): (Vec<&String>, Vec<&String>) = renamed.iter().map(|(w, r)| (w, r)).unzip();
        quote! {
            let moved = [#((#read, row.remove(#written))),*];
            for (column, value) in moved {
                if let ::core::option::Option::Some(value) = value {
                    row.insert(column.into(), value);
                }
            }
        }
    });
    let left_out: Vec<TokenStream> = names.into_iter().chain(left_out).chain(held).collect();
    let stored = if left_out.is_empty() {
        quote!()
    } else {
        quote! {
            fn stored(&self) -> ::chyabrung::Result<::chyabrung::serde_json::Value> {
                let mut value = ::chyabrung::serde_json::to_value(self)?;
                if let Some(row) = value.as_object_mut() {
                    #(#left_out)*
                }
                Ok(value)
            }
        }
    };
    let bytes: Vec<&String> = column_fields.iter().filter(|(_, _, ty)| is_bytes(ty)).map(|(col, _, _)| col).collect();
    let json: Vec<&String> = column_fields.iter().filter(|(_, _, ty)| is_json(ty)).map(|(col, _, _)| col).collect();
    // By the name of the column, or else of the field.
    let found = |name: &str| {
        let by_field = || column_fields.iter().find(|(_, i, _)| i.to_string().trim_start_matches("r#") == name);
        column_fields.iter().find(|(c, _, _)| c == name).or_else(by_field)
    };
    let field_of = |name: &str| found(name).map(|(_, i, t)| (i.clone(), t.clone()));
    let column_of = |name: &str| found(name).map_or_else(|| name.to_string(), |(c, _, _)| c.clone());

    let has = |col: &str| columns.iter().any(|c| c == col);
    let timestamps = has("created_at") && has("updated_at");
    let soft_deletes = has("deleted_at");
    let pk_name = column_of(&pk.unwrap_or_else(|| "id".to_string()));
    let Some((pk_field, pk_ty)) = field_of(&pk_name) else {
        return Err(syn::Error::new_spanned(
            &name,
            format!("{name} has no `{pk_name}` field; add one, or mark the key field with #[primary_key]"),
        ));
    };
    for col in opts.fillable.iter().chain(&opts.guarded).chain(&opts.searchable) {
        if field_of(col).is_none() {
            return Err(syn::Error::new_spanned(&name, format!("`{col}` is not a column of {name}")));
        }
    }
    let auto_key = is_integer(&pk_ty) && (pk_field == "id" || pk_field == format!("{self_snake}_id"));
    if !relations.is_empty() && !input.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(&input.generics, "relations are not supported on generic models"));
    }

    let graphql_impl = match opts.graphql {
        Some(_) if !input.generics.params.is_empty() => {
            return Err(syn::Error::new_spanned(&input.generics, "`graphql` is not supported on generic models"));
        }
        Some(extra) => crate::graphql::model(&name, &graphql_fields, extra),
        None => quote!(),
    };

    let db = quote!(::chyabrung::db);
    let mut defs = Vec::new();
    let mut methods = Vec::new();
    for r in &relations {
        let rt = &r.related;
        let field = r.field.to_string();
        let related_snake = snake(&r.related_name);
        let lit = |s: &str| LitStr::new(s, r.span);
        let model = quote!(<#rt as #db::Model>);
        let column = |col: &str, option: &str| -> syn::Result<Ident> {
            field_of(col).map(|(i, _)| i).ok_or_else(|| {
                syn::Error::new(
                    r.span,
                    format!("{name} has no `{col}` field for the `{field}` relation; add it, or name the column: #[{}({option} = \"...\")]", r.kind),
                )
            })
        };
        // This model's key for has-* / morph / many-to-many relations.
        let local_key = column_of(r.opts.local_key.as_ref().unwrap_or(&pk_name));
        let local_value = if local_key == pk_name {
            quote!(<Self as #db::Model>::primary_key_value(self))
        } else {
            let lk = column(&local_key, "local_key")?;
            quote!(#db::Value::from(::std::clone::Clone::clone(&self.#lk)))
        };
        let lk = lit(&local_key);
        let (kind, foreign_key, local_key, related_key, query) = match r.kind.as_str() {
            "has_many" | "has_one" => {
                let k = if r.kind == "has_many" { quote!(#db::RelationKind::HasMany) } else { quote!(#db::RelationKind::HasOne) };
                let fk = lit(&r.opts.foreign_key.clone().unwrap_or_else(|| format!("{self_snake}_id")));
                let query = quote!(#db::relation::has::<#rt>(#fk, #local_value));
                (k, quote!(#fk), quote!(#lk), quote!(#model::PRIMARY_KEY), query)
            }
            "belongs_to" => {
                // `author: Option<User>` uses `author_id`, else `user_id`.
                let candidates = [format!("{field}_id"), format!("{related_snake}_id")];
                let fk_name = match &r.opts.foreign_key {
                    Some(fk) => fk.clone(),
                    None => match candidates.iter().find(|c| field_of(c).is_some()) {
                        Some(c) => c.clone(),
                        None => {
                            let tried = if candidates[0] == candidates[1] {
                                format!("`{}`", candidates[0])
                            } else {
                                format!("`{}` or `{}`", candidates[0], candidates[1])
                            };
                            return Err(syn::Error::new(
                                r.span,
                                format!("{name} has no {tried} field for the `{field}` relation; add it, or name the column: #[belongs_to(foreign_key = \"...\")]"),
                            ));
                        }
                    },
                };
                let fk_ident = column(&fk_name, "foreign_key")?;
                let fk = lit(&column_of(&fk_name));
                let owner = match &r.opts.owner_key {
                    Some(o) => {
                        let o = lit(o);
                        quote!(#o)
                    }
                    None => quote!(#model::PRIMARY_KEY),
                };
                let pk_lit = lit(&pk_name);
                let query = quote!(#db::relation::belongs_to::<#rt>(#owner, #db::Value::from(::std::clone::Clone::clone(&self.#fk_ident))));
                (quote!(#db::RelationKind::BelongsTo), quote!(#fk), quote!(#pk_lit), owner, query)
            }
            "belongs_to_many" => {
                let mut pair = [self_snake.clone(), related_snake.clone()];
                pair.sort();
                let pivot = lit(&r.opts.pivot.clone().unwrap_or_else(|| pair.join("_")));
                let fpk = lit(&r.opts.foreign_pivot_key.clone().unwrap_or_else(|| format!("{self_snake}_id")));
                let rpk = lit(&r.opts.related_pivot_key.clone().unwrap_or_else(|| format!("{related_snake}_id")));
                let query = quote!(#db::relation::belongs_to_many::<#rt>(#pivot, #fpk, #rpk, #local_value));
                (
                    quote!(#db::RelationKind::BelongsToMany { pivot: #pivot, foreign_pivot_key: #fpk, related_pivot_key: #rpk }),
                    quote!(#fpk),
                    quote!(#lk),
                    quote!(#model::PRIMARY_KEY),
                    query,
                )
            }
            "morph_to" => {
                let Some(n) = &r.opts.name else {
                    return Err(syn::Error::new(
                        r.span,
                        "name the columns this model is found by: #[morph_to(name = \"commentable\")] uses `commentable_type` and `commentable_id`",
                    ));
                };
                let (type_col, id_col) = (format!("{n}_type"), format!("{n}_id"));
                let (Some((type_field, _)), Some((id_field, _))) = (field_of(&type_col), field_of(&id_col)) else {
                    return Err(syn::Error::new(r.span, format!("the `{field}` relation needs the fields `{type_col}` and `{id_col}` in {name}")));
                };
                let (type_col, id_col, pk_lit) = (lit(&column_of(&type_col)), lit(&column_of(&id_col)), lit(&pk_name));
                let value = |f: &Ident| quote!(#db::Value::from(::std::clone::Clone::clone(&self.#f)));
                let (type_value, id_value) = (value(&type_field), value(&id_field));
                let query = quote!(#db::relation::belongs_to_morph::<#rt>(#type_value, #id_value));
                (quote!(#db::RelationKind::MorphTo { type_column: #type_col }), quote!(#id_col), quote!(#pk_lit), quote!(#model::PRIMARY_KEY), query)
            }
            _ => {
                let Some(n) = &r.opts.name else {
                    return Err(syn::Error::new(r.span, format!("name the morph columns: #[{}(name = \"commentable\")]", r.kind)));
                };
                let nl = lit(n);
                let k = if r.kind == "morph_many" {
                    quote!(#db::RelationKind::MorphMany { name: #nl })
                } else {
                    quote!(#db::RelationKind::MorphOne { name: #nl })
                };
                let fk = lit(&format!("{n}_id"));
                let query = quote!(#db::relation::morph::<#rt>(#nl, <Self as #db::Model>::MORPH_NAME, #local_value));
                (k, quote!(#fk), quote!(#lk), quote!(#model::PRIMARY_KEY), query)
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
                related_scope: <#rt as #db::ModelHooks>::global_scope,
                related_morph: #model::MORPH_NAME,
                related_relations: #model::relations,
                related_columns: #model::columns,
                related_json: #model::JSON,
                normalize: #db::relation::normalize::<#rt>,
            }
        });
        let method = &r.field;
        let vis = &r.vis;
        let many = matches!(r.kind.as_str(), "has_many" | "belongs_to_many" | "morph_many");
        let doc = if many {
            format!(" The `{field}` relation as a query: `.{field}().get().await?`. `.{field}` holds it after `with(&[\"{field}\"])`.")
        } else {
            format!(" The `{field}` relation as a query: `.{field}().first().await?`. `.{field}` holds it after `with(&[\"{field}\"])`.")
        };
        methods.push(quote! {
            #[doc = #doc]
            #vis fn #method(&self) -> #db::ModelQuery<#rt> {
                #query
            }
        });
    }
    for (morph, type_field, vis, span) in &morph_tos {
        let id_col = format!("{morph}_id");
        let Some((id_field, _)) = field_of(&id_col) else {
            return Err(syn::Error::new(*span, format!("#[morph_to] on `{type_field}` needs an `{id_col}` field next to it")));
        };
        let method = Ident::new(morph, type_field.span());
        let doc = format!(" The `{morph}` parent, when it is a `P`: `.{morph}::<Post>().await?` (`None` for another type).");
        methods.push(quote! {
            #[doc = #doc]
            #vis async fn #method<P: #db::Model>(&self) -> ::chyabrung::Result<::core::option::Option<P>> {
                #db::relation::morph_to::<P>(&self.#type_field, #db::Value::from(::std::clone::Clone::clone(&self.#id_field))).await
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
    let (impl_g, ty_g, where_c) = input.generics.split_for_impl();
    let methods_impl = if methods.is_empty() {
        quote!()
    } else {
        quote! {
            impl #impl_g #name #ty_g #where_c {
                #(#methods)*
            }
        }
    };

    // The derives a model needs, unless already written.
    let have = derived(&input.attrs);
    let mut derives: Vec<TokenStream> = Vec::new();
    let mut adds_serde = false;
    for (t, path) in [
        ("Debug", quote!(::core::fmt::Debug)),
        ("Clone", quote!(::core::clone::Clone)),
        ("Serialize", quote!(::chyabrung::serde::Serialize)),
        ("Deserialize", quote!(::chyabrung::serde::Deserialize)),
    ] {
        if !have.iter().any(|h| h == t) {
            adds_serde |= t == "Serialize" || t == "Deserialize";
            derives.push(path);
        }
    }
    if !derives.is_empty() {
        input.attrs.insert(0, parse_quote!(#[derive(#(#derives),*)]));
    }
    let serde_crate_set = input
        .attrs
        .iter()
        .any(|a| a.path().is_ident("serde") && a.meta.to_token_stream().to_string().contains("crate"));
    if adds_serde && !serde_crate_set {
        input.attrs.push(parse_quote!(#[serde(crate = "::chyabrung::serde")]));
    }

    let all = |names: &[String]| names.iter().map(|name| column_of(name)).collect::<Vec<_>>();
    let (fillable, guarded, searchable) = (all(&opts.fillable), all(&opts.guarded), all(&opts.searchable));
    let morph = opts.morph_name.as_ref().map(|m| quote!(const MORPH_NAME: &'static str = #m;));
    let hooks_impl = if opts.hooks {
        quote!()
    } else {
        quote!(impl #impl_g #db::ModelHooks for #name #ty_g #where_c {})
    };
    // OpenAPI schema, unless turned off or `#[derive(Validate)]` (seen through
    // its `#[validate]` field rules) already emits one.
    let schema_impl = if opts.no_schema || crate::openapi::has_validate_rules(&input) {
        quote!()
    } else {
        crate::openapi::derive_schema(&input, crate::openapi::Side::Output, |_| quote!())?
    };
    // In handlers: `post: Post` loads the post named by the URL (`{post}` or
    // `{id}`, 404 if missing), and a model returned from a handler answers as JSON.
    // A model that is also an input type (`#[derive(Validate)]`) is read from
    // the request body instead, so it gets no URL binding.
    let url_key = input.generics.params.is_empty()
        && !crate::openapi::has_validate_rules(&input)
        && !have.iter().any(|h| h == "Validate");
    let parse_key = url_key.then(|| {
        quote! {
            fn parse_key(raw: &str) -> ::core::option::Option<#db::Value> {
                <#pk_ty as ::std::str::FromStr>::from_str(raw).ok().map(#db::Value::from)
            }
        }
    });
    let web_impl = if input.generics.params.is_empty() {
        let binding = if !url_key {
            quote!()
        } else {
            let key_probe = crate::openapi::probe(&pk_ty);
            quote! {
                impl ::chyabrung::FromRequestParts for #name {
                    async fn from_request_parts(
                        parts: &mut ::chyabrung::http::request::Parts,
                    ) -> ::chyabrung::Result<Self> {
                        let raw = #db::web::route_key(parts, #self_snake)?;
                        let key = <Self as #db::Model>::parse_key(raw)
                            .ok_or_else(|| #db::web::not_found(<Self as #db::Model>::TABLE, raw))?;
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
    } else {
        quote!()
    };
    Ok(quote! {
        #input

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
            const BYTES: &'static [&'static str] = &[#(#bytes),*];
            const JSON: &'static [&'static str] = &[#(#json),*];
            const AUTO_KEY: bool = #auto_key;
            #stored
            fn columns() -> &'static [&'static str] {
                &[#(#columns),*]
            }
            fn primary_key_value(&self) -> #db::Value {
                #db::Value::from(::std::clone::Clone::clone(&self.#pk_field))
            }
            #parse_key
            #relations_fn
        }
        #methods_impl
        #hooks_impl
        #schema_impl
        #graphql_impl
    })
}

/// The type as text, and for an `Option` the type in it.
fn inner_type(ty: &Type) -> String {
    let ty = quote!(#ty).to_string().replace(' ', "");
    ty.strip_prefix("Option<").and_then(|t| t.strip_suffix('>')).map(str::to_string).unwrap_or(ty)
}

/// `Vec<u8>` or `Option<Vec<u8>>`.
fn is_bytes(ty: &Type) -> bool {
    matches!(inner_type(ty).as_str(), "Vec<u8>" | "std::vec::Vec<u8>")
}

/// `serde_json::Value`, or an `Option` of it.
fn is_json(ty: &Type) -> bool {
    let ty = inner_type(ty);
    matches!(ty.as_str(), "Value" | "JsonValue") || ty.ends_with("serde_json::Value") || ty.ends_with("json::Value")
}

fn is_integer(ty: &Type) -> bool {
    matches!(inner_type(ty).as_str(), "i8" | "i16" | "i32" | "i64" | "u8" | "u16" | "u32" | "u64" | "isize" | "usize")
}
