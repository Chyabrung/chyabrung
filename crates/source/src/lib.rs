//! Reading an app's Rust files: its models, migrations and handlers, without
//! building it. `chy` and `chy-diagram` share this; apps do not need it.

#![forbid(unsafe_code)]

use proc_macro2::{TokenStream, TokenTree};
use std::path::{Path, PathBuf};
use quote::ToTokens;
use syn::visit::Visit;

/// A Rust file of the app.
pub struct Source {
    /// `src/controllers/post_controller.rs`
    pub path: String,
    /// Every word and sign in order, macros included, comments left out.
    pub tokens: Vec<String>,
    pub file: syn::File,
}

fn flatten(stream: TokenStream, out: &mut Vec<String>) {
    for token in stream {
        match token {
            TokenTree::Group(g) => {
                let (open, close) = match g.delimiter() {
                    proc_macro2::Delimiter::Parenthesis => ("(", ")"),
                    proc_macro2::Delimiter::Brace => ("{", "}"),
                    proc_macro2::Delimiter::Bracket => ("[", "]"),
                    proc_macro2::Delimiter::None => ("", ""),
                };
                out.push(open.into());
                flatten(g.stream(), out);
                out.push(close.into());
            }
            other => out.push(other.to_string()),
        }
    }
}

impl Source {
    pub fn parse(path: &str, code: &str) -> Option<Source> {
        let mut tokens = Vec::new();
        flatten(code.parse().ok()?, &mut tokens);
        Some(Source { path: path.replace('\\', "/"), tokens, file: syn::parse_file(code).ok()? })
    }

    /// The file name without `.rs`; for `posts/mod.rs` it is `posts`.
    pub fn module(&self) -> &str {
        let path = self.path.trim_end_matches(".rs").trim_end_matches("/mod");
        path.rsplit('/').next().unwrap_or(path)
    }

    /// Whether the word is used anywhere.
    pub fn mentions(&self, word: &str) -> bool {
        self.tokens.iter().any(|t| t == word)
    }
}

/// The files below `dir` with this extension.
pub fn files(dir: &Path, extension: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else { return out };
    for path in entries.flatten().map(|e| e.path()) {
        if path.is_dir() {
            out.extend(files(&path, extension));
        } else if path.extension().is_some_and(|e| e == extension) {
            out.push(path);
        }
    }
    out.sort();
    out
}

/// The Rust files below `dir`. Files that don't parse are left out: the
/// compiler explains those better.
pub fn read(dir: &str) -> Vec<Source> {
    files(Path::new(dir), "rs")
        .into_iter()
        .filter_map(|p| Source::parse(&p.to_string_lossy(), &std::fs::read_to_string(&p).ok()?))
        .collect()
}

/// The text of `"text"`.
pub fn literal(expr: &syn::Expr) -> Option<String> {
    match expr {
        syn::Expr::Lit(l) => match &l.lit {
            syn::Lit::Str(s) => Some(s.value()),
            _ => None,
        },
        _ => None,
    }
}

/// The texts of `&["a", "b"]`.
pub fn literals(expr: &syn::Expr) -> Vec<String> {
    match expr {
        syn::Expr::Reference(r) => literals(&r.expr),
        syn::Expr::Array(a) => a.elems.iter().filter_map(literal).collect(),
        _ => Vec::new(),
    }
}

// ---- models ---------------------------------------------------------------------

/// A relation field of a model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Relation {
    pub name: String,
    /// `has_many`, `belongs_to` and so on.
    pub kind: &'static str,
    /// The other model.
    pub related: String,
    /// The table and column that hold the other row's id.
    pub key: Option<(String, String)>,
    /// The column that id comes from, when it is not the primary key.
    pub key_of: Option<String>,
    /// For `belongs_to_many`.
    pub pivot: Option<Pivot>,
    /// `commentable` of `#[morph_many(name = "commentable")]`.
    pub morph: Option<String>,
}

/// The table between two models.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pivot {
    pub table: String,
    /// The column with the id of this model.
    pub own: String,
    /// The column with the id of the other one.
    pub other: String,
}

/// A `#[model]` struct.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Model {
    pub name: String,
    pub table: String,
    pub relations: Vec<Relation>,
}

fn has_attr<'a>(attrs: &'a [syn::Attribute], name: &str) -> Option<&'a syn::Attribute> {
    attrs.iter().find(|a| a.path().segments.last().is_some_and(|s| s.ident == name))
}

/// `key = "value"` inside an attribute.
fn option(attr: &syn::Attribute, key: &str) -> Option<String> {
    let mut found = None;
    let _ = attr.parse_nested_meta(|m| {
        if let Ok(value) = m.value() {
            let value: syn::Expr = value.parse()?;
            if m.path.is_ident(key) {
                found = literal(&value);
            }
        }
        Ok(())
    });
    found
}

fn inner_type(ty: &syn::Type) -> Option<String> {
    let syn::Type::Path(p) = ty else { return None };
    let last = p.path.segments.last()?;
    if let syn::PathArguments::AngleBracketed(args) = &last.arguments {
        if let Some(syn::GenericArgument::Type(t)) = args.args.first() {
            return inner_type(t);
        }
    }
    Some(last.ident.to_string())
}

/// The name of a model in its columns, like `#[model]` makes it: `BlogPost` → `blog_post`.
fn snake(model: &str) -> String {
    let mut snake = String::new();
    for (i, c) in model.chars().enumerate() {
        if c.is_uppercase() && i > 0 {
            snake.push('_');
        }
        snake.extend(c.to_lowercase());
    }
    snake
}

/// English plural for table names (`category` → `categories`).
pub fn plural(s: &str) -> String {
    if s.ends_with('y') && !s.ends_with("ay") && !s.ends_with("ey") && !s.ends_with("oy") && !s.ends_with("uy") {
        format!("{}ies", &s[..s.len() - 1])
    } else if s.ends_with('s') || s.ends_with('x') || s.ends_with("ch") || s.ends_with("sh") {
        format!("{s}es")
    } else {
        format!("{s}s")
    }
}

struct Structs<'a>(Vec<&'a syn::ItemStruct>);

impl<'a> Visit<'a> for Structs<'a> {
    fn visit_item_struct(&mut self, s: &'a syn::ItemStruct) {
        if has_attr(&s.attrs, "model").is_some() {
            self.0.push(s);
        }
    }

    fn visit_item_mod(&mut self, m: &'a syn::ItemMod) {
        if !is_test(&m.attrs) {
            syn::visit::visit_item_mod(self, m);
        }
    }
}

fn is_test(attrs: &[syn::Attribute]) -> bool {
    has_attr(attrs, "cfg").is_some_and(|a| a.parse_args::<syn::Path>().is_ok_and(|p| p.is_ident("test")))
}

const RELATIONS: [&str; 7] = ["has_many", "has_one", "belongs_to", "belongs_to_many", "morph_many", "morph_one", "morph_to"];

/// The relation a field is, with its attribute. `#[morph_to]` on a `_type` field marks a column.
fn relation_of(f: &syn::Field) -> Option<(&'static str, &syn::Attribute)> {
    let (kind, attr) = RELATIONS.iter().find_map(|k| Some((*k, has_attr(&f.attrs, k)?)))?;
    let column = kind == "morph_to" && f.ident.as_ref().is_some_and(|i| i.to_string().ends_with("_type"));
    (!column).then_some((kind, attr))
}

/// Whether `field` is filled by `with_count`, `with_exists`, `with_sum` and such, not a column.
fn is_aggregate(field: &str, relations: &[String]) -> bool {
    relations.iter().any(|r| {
        let Some(rest) = field.strip_prefix(r.as_str()).and_then(|rest| rest.strip_prefix('_')) else { return false };
        matches!(rest, "count" | "exists") || ["sum_", "avg_", "min_", "max_"].iter().any(|f| rest.starts_with(f))
    })
}

/// A column of a model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    /// `String` for `String` and `Option<String>`.
    pub ty: String,
    pub optional: bool,
}

/// A model and the columns it expects, as `#[model]` sees them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableModel {
    pub name: String,
    pub table: String,
    pub primary_key: String,
    pub fields: Vec<Field>,
    pub path: String,
    pub line: usize,
}

/// The `T` of `Option<T>`.
fn in_option(ty: &syn::Type) -> Option<&syn::Type> {
    let syn::Type::Path(p) = ty else { return None };
    let last = p.path.segments.last().filter(|s| s.ident == "Option")?;
    let syn::PathArguments::AngleBracketed(args) = &last.arguments else { return None };
    args.args.iter().find_map(|a| if let syn::GenericArgument::Type(t) = a { Some(t) } else { None })
}

/// The table of a model without `table = "..."`, named like `#[model]` does.
pub fn table_of(model: &str) -> String {
    plural(&snake(model))
}

/// The models of these files with their columns.
pub fn table_models(sources: &[Source]) -> Vec<TableModel> {
    let mut out = Vec::new();
    for source in sources {
        let mut structs = Structs(Vec::new());
        structs.visit_file(&source.file);
        for s in structs.0 {
            let name = s.ident.to_string();
            let model = has_attr(&s.attrs, "model");
            let of = |key: &str| model.and_then(|a| option(a, key));
            let named = |f: &syn::Field| f.ident.as_ref().map(|i| i.to_string().trim_start_matches("r#").to_string());
            let is_relation = |f: &syn::Field| relation_of(f).is_some();
            let relations: Vec<String> = s.fields.iter().filter(|f| is_relation(f)).filter_map(named).collect();
            let key = s.fields.iter().find(|f| has_attr(&f.attrs, "primary_key").is_some()).and_then(named);
            let fields = s.fields.iter().filter_map(|f| {
                let name = named(f)?;
                if is_relation(f) || is_aggregate(&name, &relations) || has_attr(&f.attrs, "not_column").is_some() {
                    return None;
                }
                let inner = in_option(&f.ty);
                let ty = inner.unwrap_or(&f.ty).to_token_stream().to_string().replace(' ', "");
                // With `#[serde(...)]` the column can be read in another way.
                let ty = if has_attr(&f.attrs, "serde").is_some() { format!("{ty} with serde") } else { ty };
                Some(Field { name, ty, optional: inner.is_some() })
            });
            out.push(TableModel {
                table: of("table").unwrap_or_else(|| table_of(&name)),
                primary_key: key.or_else(|| of("primary_key")).unwrap_or_else(|| "id".into()),
                fields: fields.collect(),
                path: source.path.clone(),
                line: s.ident.span().start().line,
                name,
            });
        }
    }
    out
}

/// The tables and columns the migrations of this app make.
pub fn migration_columns() -> Columns {
    let mut columns = Columns::default();
    for m in read("migrations") {
        read_migration(&m, &mut columns);
    }
    columns
}

/// The models declared in these files.
pub fn models(sources: &[Source]) -> Vec<Model> {
    let mut structs = Structs(Vec::new());
    for s in sources {
        structs.visit_file(&s.file);
    }
    let table = |name: &str| {
        let own = structs.0.iter().find(|s| s.ident == name).and_then(|s| option(has_attr(&s.attrs, "model")?, "table"));
        own.unwrap_or_else(|| table_of(name))
    };
    structs
        .0
        .iter()
        .map(|s| {
            let name = s.ident.to_string();
            let columns: Vec<String> = s.fields.iter().filter_map(|f| f.ident.as_ref()).map(ToString::to_string).collect();
            let relations = s.fields.iter().filter_map(|f| {
                let field = f.ident.as_ref()?.to_string();
                let (kind, attr) = relation_of(f)?;
                let related = inner_type(&f.ty)?;
                let key = option(attr, "foreign_key");
                let key = match kind {
                    "has_many" | "has_one" => Some((table(&related), key.unwrap_or_else(|| format!("{}_id", snake(&name))))),
                    "belongs_to" => key
                        .or_else(|| [format!("{field}_id"), format!("{}_id", snake(&related))].into_iter().find(|c| columns.contains(c)))
                        .map(|k| (table(&name), k)),
                    _ => None,
                };
                let key_of = option(attr, if kind == "belongs_to" { "owner_key" } else { "local_key" });
                let pivot = (kind == "belongs_to_many").then(|| {
                    let mut pair = [snake(&name), snake(&related)];
                    pair.sort();
                    Pivot {
                        table: option(attr, "pivot").unwrap_or_else(|| pair.join("_")),
                        own: option(attr, "foreign_pivot_key").unwrap_or_else(|| format!("{}_id", snake(&name))),
                        other: option(attr, "related_pivot_key").unwrap_or_else(|| format!("{}_id", snake(&related))),
                    }
                });
                Some(Relation { name: field, kind, related, key, key_of, pivot, morph: option(attr, "name") })
            });
            Model { relations: relations.collect(), table: table(&name), name: name.clone() }
        })
        .collect()
}

// ---- queries in loops -----------------------------------------------------------

/// A query inside a `for` loop.
#[derive(Debug, PartialEq, Eq)]
pub struct LoopQuery {
    pub line: usize,
    pub fix: String,
}

struct Loops<'a> {
    models: &'a [Model],
    depth: usize,
    found: Vec<LoopQuery>,
}

const READS: &[&str] = &["get", "first", "first_or_fail", "find", "find_by", "count", "exists", "all", "sum", "avg", "min", "max", "pluck", "paginate"];
const INSERTS: &[&str] = &["create", "force_create", "insert", "insert_get_id"];

impl Loops<'_> {
    /// What to do instead, if `expr` asks the database.
    fn fix(&self, expr: &syn::Expr) -> Option<String> {
        let mut methods = Vec::new();
        let mut root = expr;
        while let syn::Expr::MethodCall(call) = root {
            methods.push(call);
            root = &call.receiver;
        }
        let relation = |name: &str| self.models.iter().find(|m| m.relations.iter().any(|r| r.name == name));
        let with = |name: &str| match relation(name) {
            Some(m) => format!("load `{name}` together with the list: {}::with(&[\"{name}\"])", m.name),
            None => format!("load `{name}` together with the list: .with(&[\"{name}\"])"),
        };
        let mut start = None;
        if let syn::Expr::Call(call) = root {
            if let syn::Expr::Path(p) = &*call.func {
                let mut parts = p.path.segments.iter().rev();
                let (function, ty) = (parts.next()?.ident.to_string(), parts.next().map(|t| t.ident.to_string()));
                if ty.is_some_and(|t| self.models.iter().any(|m| m.name == t)) {
                    start = Some(function);
                }
            }
        }
        // `post.load(&["author"])`
        if let Some(load) = methods.first().filter(|m| m.method == "load") {
            let name = load.args.first().map(literals).and_then(|l| l.into_iter().next())?;
            return Some(with(&name));
        }
        let last = methods.first().map(|m| m.method.to_string()).or_else(|| start.clone())?;
        // `post.comments().get()`
        let through = methods.last().filter(|m| m.args.is_empty() && relation(&m.method.to_string()).is_some()).map(|m| m.method.to_string());
        if let Some(name) = through.filter(|_| methods.len() > 1 && READS.contains(&last.as_str())) {
            return Some(match last.as_str() {
                "count" => format!("count them with the list: .with_count(&[\"{name}\"])"),
                "exists" => format!("ask it with the list: .with_exists(&[\"{name}\"])"),
                "sum" | "avg" | "min" | "max" => format!("get it with the list: .with_{last}(\"{name}\", \"..\")"),
                _ => with(&name),
            });
        }
        if start.is_none() && !methods.iter().any(|m| m.method == "table") {
            return None;
        }
        if INSERTS.contains(&last.as_str()) {
            return Some("insert the rows together after the loop: db.table(\"..\").insert_many(&rows).await?".into());
        }
        READS.contains(&last.as_str()).then(|| "read all rows in one query before the loop: .where_in(\"id\", ids)".into())
    }
}

/// `for x in ["a", "b"]` and `for page in items.chunks(100)` are few rounds.
fn is_short(expr: &syn::Expr) -> bool {
    match expr {
        syn::Expr::Array(_) => true,
        syn::Expr::Reference(r) => is_short(&r.expr),
        syn::Expr::MethodCall(m) => m.method == "chunks" || is_short(&m.receiver),
        _ => false,
    }
}

impl<'a> Visit<'a> for Loops<'_> {
    fn visit_item_mod(&mut self, m: &'a syn::ItemMod) {
        let test = is_test(&m.attrs);
        if !test {
            syn::visit::visit_item_mod(self, m);
        }
    }

    fn visit_expr_for_loop(&mut self, l: &'a syn::ExprForLoop) {
        self.visit_expr(&l.expr);
        let counts = usize::from(!is_short(&l.expr));
        self.depth += counts;
        self.visit_block(&l.body);
        self.depth -= counts;
    }

    fn visit_expr_await(&mut self, e: &'a syn::ExprAwait) {
        if self.depth > 0 {
            if let Some(fix) = self.fix(&e.base) {
                let line = e.await_token.span.start().line;
                self.found.push(LoopQuery { line, fix });
            }
        }
        syn::visit::visit_expr_await(self, e);
    }
}

/// Queries that run once per round of a `for` loop.
pub fn loop_queries(source: &Source, models: &[Model]) -> Vec<LoopQuery> {
    let mut loops = Loops { models, depth: 0, found: Vec::new() };
    loops.visit_file(&source.file);
    loops.found
}

// ---- handlers ---------------------------------------------------------------------

/// A function in `src/controllers/` that no route uses.
#[derive(Debug, PartialEq, Eq)]
pub struct Unused {
    pub path: String,
    pub line: usize,
    /// `PostController::archive`
    pub name: String,
}

struct Handler {
    path: String,
    line: usize,
    /// The type or module it belongs to.
    owner: String,
    name: String,
    method: bool,
    /// Added by `controllers!()`: `#[controller(resource = "/posts")]`.
    listed: bool,
}

/// What `route.resource("/posts", PostController)` connects.
const ACTIONS: &[&str] = &["index", "create", "store", "show", "edit", "update", "destroy"];

fn handlers(source: &Source) -> Vec<Handler> {
    let mut out = Vec::new();
    let mut add = |owner: String, sig: &syn::Signature, method: bool, listed: bool| {
        out.push(Handler { path: source.path.clone(), line: sig.ident.span().start().line, owner, name: sig.ident.to_string(), method, listed });
    };
    for item in &source.file.items {
        match item {
            syn::Item::Fn(f) if f.sig.asyncness.is_some() && matches!(f.vis, syn::Visibility::Public(_)) => {
                add(source.module().to_string(), &f.sig, false, false);
            }
            syn::Item::Impl(i) if i.trait_.is_none() && has_attr(&i.attrs, "controller").is_some() => {
                let listed = has_attr(&i.attrs, "controller").and_then(|a| option(a, "resource")).is_some();
                let Some(owner) = inner_type(&i.self_ty) else { continue };
                for item in &i.items {
                    if let syn::ImplItem::Fn(f) = item {
                        if f.sig.asyncness.is_some() {
                            add(owner.clone(), &f.sig, true, listed);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// Whether anything refers to this handler.
fn is_used(h: &Handler, all: &[Handler], sources: &[Source]) -> bool {
    let action = h.method && ACTIONS.contains(&h.name.as_str());
    if action && h.listed && sources.iter().any(|s| s.tokens.windows(2).any(|w| w[0] == "controllers" && w[1] == "!")) {
        return true;
    }
    sources.iter().any(|s| {
        let t = &s.tokens;
        (0..t.len()).any(|i| {
            let before = |n: usize| i.checked_sub(n).map_or("", |j| t[j].as_str());
            // `route.resource("/posts", PostController)`: the type on its own.
            if action && t[i] == h.owner {
                let after = t.get(i + 1).map_or("", String::as_str);
                return matches!(after, ")" | ",") && (1..14).any(|n| before(n) == "resource");
            }
            if t[i] != h.name || before(1) == "fn" {
                return false;
            }
            if before(1) == "." {
                return h.method;
            }
            if (before(1), before(2)) != (":", ":") {
                return !h.method;
            }
            // `Owner::name`; another name in front can be an alias, unless it
            // is the owner of a different handler.
            let owner = before(3);
            owner == h.owner || owner == "Self" || !all.iter().any(|o| o.name == h.name && o.owner == owner)
        })
    })
}

/// Handlers in `src/controllers/` that nothing refers to.
pub fn unused_handlers(sources: &[Source]) -> Vec<Unused> {
    let all: Vec<Handler> = sources.iter().filter(|s| s.path.contains("src/controllers/")).flat_map(handlers).collect();
    all.iter()
        .filter(|h| !is_used(h, &all, sources))
        .map(|h| Unused { path: h.path.clone(), line: h.line, name: format!("{}::{}", h.owner, h.name) })
        .collect()
}

// ---- indexes ----------------------------------------------------------------------

/// The columns of the migrations, and those with an index.
#[derive(Debug, Default)]
pub struct Columns {
    pub all: Vec<(String, String)>,
    pub indexed: Vec<(String, String)>,
}

struct Migration<'a> {
    table: Option<String>,
    columns: &'a mut Columns,
}

impl<'a> Visit<'a> for Migration<'_> {
    fn visit_expr_method_call(&mut self, call: &'a syn::ExprMethodCall) {
        let method = call.method.to_string();
        let closure = call.args.iter().any(|a| matches!(a, syn::Expr::Closure(_)));
        if closure && matches!(method.as_str(), "create" | "alter") {
            let outer = std::mem::replace(&mut self.table, call.args.first().and_then(literal));
            syn::visit::visit_expr_method_call(self, call);
            self.table = outer;
            return;
        }
        if let Some(table) = self.table.clone() {
            let mut names = vec![method.clone()];
            let mut root = call;
            while let syn::Expr::MethodCall(inner) = &*root.receiver {
                names.push(inner.method.to_string());
                root = inner;
            }
            if matches!(method.as_str(), "index_on" | "unique_on") {
                // An index over several columns helps queries on the first one.
                if let Some(first) = call.args.first().map(literals).and_then(|l| l.into_iter().next()) {
                    self.columns.indexed.push((table, first));
                }
            } else if let Some(column) = root.args.first().and_then(literal) {
                if names.iter().any(|n| n == "index" || n == "unique") {
                    self.columns.indexed.push((table.clone(), column.clone()));
                }
                self.columns.all.push((table, column));
            }
            return;
        }
        syn::visit::visit_expr_method_call(self, call);
    }
}

/// Read a migration written in Rust. Only `up` counts.
pub fn read_migration(source: &Source, columns: &mut Columns) {
    for item in &source.file.items {
        if let syn::Item::Fn(f) = item {
            if f.sig.ident != "down" {
                Migration { table: None, columns }.visit_item_fn(f);
            }
        }
    }
}

/// `CREATE INDEX name ON posts (user_id)` in SQL.
pub fn read_sql_indexes(sql: &str, columns: &mut Columns) {
    static INDEX: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let index = INDEX.get_or_init(|| {
        regex::Regex::new(r#"(?i)create\s+(?:unique\s+)?index\s[^;]*?\son\s+["`]?(\w+)["`]?\s*\(\s*["`]?(\w+)"#).expect("valid pattern")
    });
    columns.indexed.extend(index.captures_iter(sql).map(|c| (c[1].to_string(), c[2].to_string())));
}

/// Relation columns that a migration made without an index.
pub fn missing_indexes(models: &[Model], columns: &Columns) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = models
        .iter()
        .flat_map(|m| &m.relations)
        .filter_map(|r| r.key.clone())
        .filter(|k| columns.all.contains(k) && !columns.indexed.contains(k))
        .collect();
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src(path: &str, code: &str) -> Source {
        Source::parse(path, code).expect("valid Rust")
    }

    const MODELS: &str = r#"
        #[model]
        pub struct Post { pub id: i64, pub user_id: i64, #[belongs_to] pub author: Option<User>, #[has_many] pub comments: Vec<Comment>,
            #[morph_to] pub about_type: String, #[morph_to(name = "about")] pub page: Option<Page> }
        #[model(table = "people")]
        pub struct User { pub id: i64, #[has_many(foreign_key = "writer_id")] pub notes: Vec<Note> }
        pub struct Plain { pub id: i64 }
    "#;

    #[test]
    fn finds_models_and_their_keys() {
        let m = models(&[src("src/models.rs", MODELS)]);
        assert_eq!(m.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["Post", "User"]);
        let key = |t: &str, c: &str| Some((t.to_string(), c.to_string()));
        assert_eq!(m[0].relations[0].key, key("posts", "user_id"));
        assert_eq!(m[0].relations[1].key, key("comments", "post_id"));
        assert_eq!((m[0].relations.len(), m[0].relations[2].name.as_str()), (3, "page"), "a `_type` field is a column");
        assert_eq!(m[1].relations[0].key, key("notes", "writer_id"));
        assert_eq!((m[1].table.as_str(), m[0].relations[2].morph.as_deref()), ("people", Some("about")));
        let many = models(&[src("src/a.rs", "#[model] struct User { id: i64, #[belongs_to_many] roles: Vec<AdminRole> }")]);
        let pivot = many[0].relations[0].pivot.as_ref().unwrap();
        assert_eq!([&pivot.table, &pivot.own, &pivot.other], ["admin_role_user", "user_id", "admin_role_id"]);
    }

    #[test]
    fn finds_queries_in_loops() {
        let m = models(&[src("src/models.rs", MODELS)]);
        let code = r#"
            async fn bad(posts: Vec<Post>, db: Db) -> Result<()> {
                for post in &posts {
                    let a = post.author().first().await?;
                    let n = post.comments().count().await?;
                    let u: User = User::find(post.user_id).await?;
                    let r = db.table("x").where_("id", 1).get().await?;
                    Post::create(&json!({})).await?;
                    mailer.send(post).await?;
                }
                Ok(())
            }
            async fn good(posts: Vec<Post>) -> Result<()> {
                let users = User::query().where_in("id", ids).get().await?;
                for name in ["a", "b"] { Post::find_by("slug", name).await?; }
                for part in posts.chunks(100) { Post::query().get().await?; }
                Ok(())
            }
            #[cfg(test)]
            mod tests { async fn t() { for i in 0..3 { Post::find(i).await; } } }
        "#;
        let found = loop_queries(&src("src/a.rs", code), &m);
        assert_eq!(found.iter().map(|f| f.line).collect::<Vec<_>>(), [4, 5, 6, 7, 8]);
        assert!(found[0].fix.contains("Post::with(&[\"author\"])"), "{}", found[0].fix);
        assert!(found[1].fix.contains(".with_count(&[\"comments\"])"));
        assert!(found[2].fix.contains("where_in"));
        assert!(found[4].fix.contains("insert_many"));
    }

    #[test]
    fn finds_handlers_without_a_route() {
        let controllers = r#"
            #[controller]
            impl PostController {
                async fn index() {} async fn archive() {} async fn publish() {}
            }
            #[controller]
            impl TagController { async fn index() {} }
            #[controller(resource = "/likes")]
            impl LikeController { async fn index() {} async fn count() {} }
        "#;
        let sources = [
            src("src/controllers/post_controller.rs", controllers),
            src("src/controllers/home.rs", "pub async fn page() {} pub async fn old() {} async fn private() {}"),
            src("src/controllers/about.rs", "pub async fn page() {}"),
            src(
                "src/routes.rs",
                r#"fn r(route: &mut Route) {
                    route.resource("/posts", PostController);
                    route.post("/p", PostController::publish);
                    route.get("/", home::page);
                    route.controllers(controllers!());
                }"#,
            ),
        ];
        let names: Vec<String> = unused_handlers(&sources).into_iter().map(|u| u.name).collect();
        assert_eq!(names, ["PostController::archive", "TagController::index", "LikeController::count", "home::old", "about::page"]);
    }

    #[test]
    fn finds_relation_columns_without_an_index() {
        let m = models(&[src("src/models.rs", MODELS)]);
        let migration = |keys: &str| {
            let code = format!("pub fn up(schema: &mut Schema) {{ schema.create(\"posts\", |table| {{ table.id(); {keys} }}); }}");
            let mut c = Columns::default();
            read_migration(&src("migrations/1.rs", &code), &mut c);
            c
        };
        let missing = [("posts".to_string(), "user_id".to_string())];
        assert_eq!(missing_indexes(&m, &migration("table.foreign_id(\"user_id\").constrained();")), missing);
        for fine in [
            "table.foreign_id(\"user_id\").constrained().index();",
            "table.foreign_id(\"user_id\"); table.index_on(&[\"user_id\", \"title\"]);",
            "table.string(\"title\");",
        ] {
            assert!(missing_indexes(&m, &migration(fine)).is_empty(), "{fine}");
        }
        let mut c = migration("table.foreign_id(\"user_id\");");
        read_sql_indexes("CREATE INDEX posts_user ON \"posts\" (\"user_id\");", &mut c);
        assert!(missing_indexes(&m, &c).is_empty());
    }
}
