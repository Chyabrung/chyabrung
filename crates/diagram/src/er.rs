//! The tables of an app and how they belong together, from its migrations and
//! models. Nothing is built and no database is asked.

use crate::svg::{Card, Line, Picture, Row, Sign};
use chyabrung_source::{self as source, literal, literals, plural, Source};
use std::path::Path;
use syn::visit::Visit;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Column {
    pub name: String,
    /// `string`, `big_integer`: the method that makes it in a migration.
    pub ty: String,
    /// Part of the primary key.
    pub key: bool,
    pub unique: bool,
    /// `NULL` is allowed.
    pub optional: bool,
    /// The table and column of its foreign key.
    pub references: Option<(String, String)>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Table {
    pub name: String,
    /// The models that use it.
    pub models: Vec<String>,
    pub columns: Vec<Column>,
}

impl Table {
    /// Its primary key, when that is one column.
    fn key(&self) -> Option<&str> {
        let mut keys = self.columns.iter().filter(|c| c.key);
        keys.next().filter(|_| keys.next().is_none()).map(|c| c.name.as_str())
    }
}

/// A row of `table` points to a row of `parent`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub table: usize,
    pub column: String,
    pub parent: usize,
    pub parent_column: String,
    /// At most one row points to the same parent.
    pub one: bool,
    /// The row can be without a parent.
    pub optional: bool,
    /// The parent can also be in another table.
    pub morph: bool,
}

#[derive(Debug, Default)]
pub struct Er {
    pub tables: Vec<Table>,
    pub links: Vec<Link>,
    /// What points to a table that nothing makes: `posts.user_id` and `users`.
    pub missing: Vec<(String, String)>,
}

// ---- migrations -------------------------------------------------------------------

/// Plays the migrations, oldest first.
#[derive(Default)]
struct Migrations(Vec<Table>);

impl Migrations {
    fn run(&mut self, source: &Source) {
        for item in &source.file.items {
            if let syn::Item::Fn(f) = item {
                if f.sig.ident != "down" {
                    self.visit_item_fn(f);
                }
            }
        }
    }

    fn rename_table(&mut self, from: &str, to: &str) {
        for table in &mut self.0 {
            if table.name == from {
                table.name = to.into();
            }
            for (name, _) in table.columns.iter_mut().filter_map(|c| c.references.as_mut()) {
                if name == from {
                    *name = to.into();
                }
            }
        }
    }
}

impl<'a> Visit<'a> for Migrations {
    fn visit_expr_method_call(&mut self, call: &'a syn::ExprMethodCall) {
        let method = call.method.to_string();
        let text = |n: usize| call.args.iter().nth(n).and_then(literal);
        match (method.as_str(), text(0), call.args.iter().nth(1)) {
            ("create" | "alter", Some(name), Some(syn::Expr::Closure(closure))) => {
                let Some(syn::Pat::Ident(blueprint)) = closure.inputs.first() else { return };
                let at = self.0.iter().position(|t| t.name == name).unwrap_or_else(|| {
                    self.0.push(Table { name, ..Table::default() });
                    self.0.len() - 1
                });
                let mut changes = Changes { blueprint: blueprint.ident.to_string(), table: &mut self.0[at], renames: Vec::new() };
                changes.visit_expr(&closure.body);
                let renames = changes.renames;
                let table = self.0[at].name.clone();
                for (from, to) in renames {
                    for (_, column) in self.0.iter_mut().flat_map(|t| &mut t.columns).filter_map(|c| c.references.as_mut()).filter(|(t, _)| *t == table) {
                        if *column == from {
                            column.clone_from(&to);
                        }
                    }
                }
            }
            ("drop" | "drop_if_exists", Some(name), None) => self.0.retain(|t| t.name != name),
            ("rename", Some(from), Some(to)) => {
                if let Some(to) = literal(to) {
                    self.rename_table(&from, &to);
                }
            }
            _ => syn::visit::visit_expr_method_call(self, call),
        }
    }
}

/// What the closure of `schema.create` or `schema.alter` does to a table.
struct Changes<'t> {
    /// `table` in `|table| { ... }`.
    blueprint: String,
    table: &'t mut Table,
    renames: Vec<(String, String)>,
}

impl Changes<'_> {
    fn add(&mut self, name: &str, ty: &str, optional: bool) -> &mut Column {
        let at = self.table.columns.iter().position(|c| c.name == name).unwrap_or_else(|| {
            self.table.columns.push(Column { name: name.into(), ..Column::default() });
            self.table.columns.len() - 1
        });
        let column = &mut self.table.columns[at];
        column.ty = ty.into();
        column.optional = optional;
        column
    }

    fn mark(&mut self, names: &[String], change: impl Fn(&mut Column)) {
        self.table.columns.iter_mut().filter(|c| names.contains(&c.name)).for_each(change);
    }

    /// `table.foreign_id("user_id").constrained().nullable()`, call by call.
    fn apply(&mut self, calls: &[&syn::ExprMethodCall]) {
        let Some((first, rest)) = calls.split_first() else { return };
        let text = |call: &syn::ExprMethodCall, n: usize| call.args.iter().nth(n).and_then(literal);
        let list = first.args.first().map(literals).unwrap_or_default();
        let method = first.method.to_string();
        let (name, ty) = match (method.as_str(), text(first, 0)) {
            ("timestamps", _) => {
                self.add("created_at", "timestamp", true);
                self.add("updated_at", "timestamp", true);
                return;
            }
            ("soft_deletes", _) => {
                self.add("deleted_at", "timestamp", true);
                return;
            }
            ("primary", _) => return self.mark(&list, |c| c.key = true),
            ("unique_on", _) if list.len() == 1 => return self.mark(&list, |c| c.unique = true),
            ("rename_column", Some(from)) => {
                if let Some(to) = text(first, 1) {
                    self.mark(std::slice::from_ref(&from), |c| c.name.clone_from(&to));
                    self.renames.push((from, to));
                }
                return;
            }
            ("drop_column", Some(name)) => return self.table.columns.retain(|c| c.name != name),
            ("id", _) => ("id".to_string(), "id"),
            ("string_len", Some(name)) => (name, "string"),
            ("foreign_id", Some(name)) => (name, "big_integer"),
            (ty, Some(name)) => (name, ty),
            _ => return,
        };
        let optional = rest.iter().any(|c| c.method == "nullable");
        let column = self.add(&name, ty, optional);
        column.key |= ty == "id";
        for call in rest {
            match call.method.to_string().as_str() {
                "unique" => column.unique = true,
                "primary" => column.key = true,
                "constrained" => column.references = Some((plural(name.strip_suffix("_id").unwrap_or(&name)), "id".into())),
                "constrained_to" => column.references = text(call, 0).map(|t| (t, "id".into())),
                "references" => column.references = text(call, 0).zip(text(call, 1)),
                _ => {}
            }
        }
    }
}

impl<'a> Visit<'a> for Changes<'_> {
    fn visit_expr_method_call(&mut self, call: &'a syn::ExprMethodCall) {
        let mut calls = vec![call];
        let mut root = &*call.receiver;
        while let syn::Expr::MethodCall(inner) = root {
            calls.push(inner);
            root = &inner.receiver;
        }
        if matches!(root, syn::Expr::Path(p) if p.path.is_ident(&self.blueprint)) {
            calls.reverse();
            self.apply(&calls);
        } else {
            syn::visit::visit_expr_method_call(self, call);
        }
    }
}

// ---- models -----------------------------------------------------------------------

/// The type of a model's field, in the words of a migration.
fn type_name(rust: &str) -> String {
    match rust {
        "String" => "string",
        "i64" | "u64" => "big_integer",
        "i8" | "i16" | "i32" | "u8" | "u16" | "u32" => "integer",
        "f32" | "f64" => "float",
        "bool" => "boolean",
        "Timestamp" => "timestamp",
        "Uuid" => "uuid",
        other => other.trim_end_matches(" with serde"),
    }
    .to_string()
}

impl Er {
    /// The app in this folder, with the plugins in its `plugins/`.
    pub fn read(app: &Path) -> Er {
        let mut roots = vec![app.to_path_buf()];
        let mut plugins: Vec<_> = std::fs::read_dir(app.join("plugins")).into_iter().flatten().flatten().map(|e| e.path()).collect();
        plugins.sort();
        roots.extend(plugins);
        let all = |dir: &str| roots.iter().flat_map(|r| source::read(&r.join(dir).to_string_lossy())).collect::<Vec<_>>();
        Er::new(&all("src"), &all("migrations"))
    }

    pub fn new(sources: &[Source], migrations: &[Source]) -> Er {
        let mut made = Migrations::default();
        migrations.iter().for_each(|m| made.run(m));
        let mut er = Er { tables: made.0, ..Er::default() };
        for model in source::table_models(sources) {
            let at = er.table(&model.table);
            let table = &mut er.tables[at];
            table.models.push(model.name);
            // Migrations in SQL are not read: then the model knows the columns.
            for field in model.fields {
                if !table.columns.iter().any(|c| c.name == field.name) {
                    let key = field.name == model.primary_key;
                    table.columns.push(Column { ty: type_name(&field.ty), key, optional: field.optional, name: field.name, ..Column::default() });
                }
            }
        }
        er.connect(&source::models(sources));
        er.tables.retain(|t| !t.columns.is_empty());
        er
    }

    fn position(&self, name: &str) -> Option<usize> {
        self.tables.iter().position(|t| t.name == name)
    }

    fn table(&mut self, name: &str) -> usize {
        self.position(name).unwrap_or_else(|| {
            self.tables.push(Table { name: name.into(), ..Table::default() });
            self.tables.len() - 1
        })
    }

    fn connect(&mut self, models: &[source::Model]) {
        let keys = self.tables.iter().flat_map(|t| t.columns.iter().map(move |c| (t, c)));
        let keys: Vec<_> = keys.filter_map(|(t, c)| Some((t.name.clone(), c.name.clone(), c.references.clone()?))).collect();
        for (table, column, (parent, parent_column)) in keys {
            self.link((&table, &column), (&parent, Some(&parent_column)), false, false);
        }
        for model in models {
            let own = model.table.as_str();
            for r in &model.relations {
                let Some(other) = models.iter().find(|m| m.name == r.related).map(|m| m.table.as_str()) else {
                    self.missing.push((format!("{}.{}", model.name, r.name), r.related.clone()));
                    continue;
                };
                let key_of = r.key_of.as_deref();
                let morph = r.morph.as_ref().map(|name| format!("{name}_id"));
                match (r.kind, &r.key, &r.pivot, &morph) {
                    ("has_many" | "has_one", Some((_, key)), ..) => self.link((other, key), (own, key_of), r.kind == "has_one", false),
                    ("belongs_to", Some((_, key)), ..) => self.link((own, key), (other, key_of), false, false),
                    ("belongs_to_many", _, Some(pivot), _) => {
                        let at = self.table(&pivot.table);
                        for name in [&pivot.own, &pivot.other] {
                            let columns = &mut self.tables[at].columns;
                            if !columns.iter().any(|c| c.name == *name) {
                                columns.push(Column { name: name.clone(), ty: "big_integer".into(), ..Column::default() });
                            }
                        }
                        self.link((&pivot.table, &pivot.own), (own, key_of), false, false);
                        self.link((&pivot.table, &pivot.other), (other, None), false, false);
                    }
                    ("morph_many" | "morph_one", _, _, Some(key)) => self.link((other, key), (own, key_of), r.kind == "morph_one", true),
                    ("morph_to", _, _, Some(key)) => self.link((own, key), (other, None), false, true),
                    _ => {}
                }
            }
        }
    }

    fn link(&mut self, (table, column): (&str, &str), (parent, parent_column): (&str, Option<&str>), one: bool, morph: bool) {
        let Some(at) = self.position(table) else { return };
        let Some(to) = self.position(parent) else {
            self.missing.push((format!("{table}.{column}"), parent.into()));
            return;
        };
        let parent_column = parent_column.or(self.tables[to].key()).unwrap_or("id").to_string();
        let own = self.tables[at].columns.iter().find(|c| c.name == column);
        let one = one || own.is_some_and(|c| c.unique) || self.tables[at].key() == Some(column);
        let optional = own.is_some_and(|c| c.optional);
        // `has_many` on one side and `belongs_to` on the other are the same link.
        match self.links.iter_mut().find(|l| l.table == at && l.column == column && l.parent == to) {
            Some(same) => same.one |= one,
            None => self.links.push(Link { table: at, column: column.into(), parent: to, parent_column, one, optional, morph }),
        }
    }

    /// Whether this column points to another table.
    pub fn is_foreign(&self, table: usize, column: &str) -> bool {
        self.links.iter().any(|l| l.table == table && l.column == column)
    }
}

/// The tables as cards, and the relations as lines.
pub fn picture(er: &Er) -> Picture {
    let card = |(number, table): (usize, &Table)| Card {
        title: table.name.clone(),
        note: table.models.join(", "),
        rows: table
            .columns
            .iter()
            .map(|c| {
                let (mark, tone) = match (c.key, er.is_foreign(number, &c.name), c.unique) {
                    (true, ..) => ("PK", "key"),
                    (_, true, _) => ("FK", ""),
                    (.., true) => ("UQ", ""),
                    _ => ("", ""),
                };
                let note = format!("{}{}", c.ty.replace('_', " "), if c.optional { "?" } else { "" });
                Row { mark: mark.into(), tone, text: c.name.clone(), note }
            })
            .collect(),
    };
    let row = |table: usize, column: &str| (table, er.tables[table].columns.iter().position(|c| c.name == column));
    let line = |l: &Link| Line {
        from: row(l.table, &l.column),
        to: row(l.parent, &l.parent_column),
        signs: (if l.one { Sign::OneOrNone } else { Sign::Many }, if l.optional { Sign::OneOrNone } else { Sign::One }),
        many: Some(!l.one),
        dashed: l.morph,
        title: format!("{}.{} → {}.{}", er.tables[l.table].name, l.column, er.tables[l.parent].name, l.parent_column),
    };
    Picture { cards: er.tables.iter().enumerate().map(card).collect(), lines: er.links.iter().map(line).collect(), first: None }
}

/// A diagram that GitHub, GitLab and many editors draw themselves.
pub fn mermaid(er: &Er) -> String {
    let word = |s: &str| s.chars().map(|c| if c.is_alphanumeric() || c == '_' { c } else { '_' }).collect::<String>();
    let mut out = String::from("erDiagram\n");
    for (i, table) in er.tables.iter().enumerate() {
        out.push_str(&format!("    {} {{\n", word(&table.name)));
        for c in &table.columns {
            let marks = [(c.key, "PK"), (er.is_foreign(i, &c.name), "FK"), (c.unique, "UK")];
            let marks: Vec<&str> = marks.iter().filter(|m| m.0).map(|m| m.1).collect();
            let marks = if marks.is_empty() { String::new() } else { format!(" {}", marks.join(", ")) };
            let note = if c.optional { " \"optional\"" } else { "" };
            out.push_str(&format!("        {} {}{marks}{note}\n", word(&c.ty).trim_matches('_'), word(&c.name)));
        }
        out.push_str("    }\n");
    }
    for l in &er.links {
        let (parent, line, child) = (if l.optional { "|o" } else { "||" }, if l.morph { ".." } else { "--" }, if l.one { "o|" } else { "o{" });
        let (from, to) = (word(&er.tables[l.parent].name), word(&er.tables[l.table].name));
        out.push_str(&format!("    {from} {parent}{line}{child} {to} : {}\n", word(&l.column)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn er(models: &str, migrations: &[&str]) -> Er {
        let parse = |code: &str| Source::parse("a.rs", code).expect("valid Rust");
        Er::new(&[parse(models)], &migrations.iter().map(|m| parse(m)).collect::<Vec<_>>())
    }

    fn links(er: &Er) -> Vec<String> {
        let show = |l: &Link| {
            let marks = [(l.one, " one"), (l.optional, " optional"), (l.morph, " morph")];
            let marks: String = marks.iter().filter(|m| m.0).map(|m| m.1).collect();
            format!("{}.{} > {}.{}{marks}", er.tables[l.table].name, l.column, er.tables[l.parent].name, l.parent_column)
        };
        er.links.iter().map(show).collect()
    }

    fn columns(er: &Er, table: &str) -> Vec<String> {
        let table = er.tables.iter().find(|t| t.name == table).expect("the table");
        table.columns.iter().map(|c| format!("{} {}{}", c.name, c.ty, if c.optional { "?" } else { "" })).collect()
    }

    #[test]
    fn plays_the_migrations_in_order() {
        let er = er(
            "",
            &[
                r#"pub fn up(schema: &mut Schema) {
                    schema.create("people", |table| { table.id(); table.string_len("mail", 90).unique(); table.string("old"); table.timestamps(); });
                    schema.create("posts", |t| {
                        t.id();
                        t.foreign_id("author_id").constrained_to("people").cascade_on_delete();
                        t.decimal("price", 10, 2).default("0");
                        t.string("state");
                    });
                    schema.create("gone", |t| { t.id(); });
                }
                pub fn down(schema: &mut Schema) { schema.drop_if_exists("posts"); schema.drop_if_exists("people"); }"#,
                r#"pub fn up(schema: &mut Schema) {
                    schema.rename("people", "users");
                    schema.alter("users", |table| { table.rename_column("mail", "email"); table.drop_column("old"); });
                    schema.alter("posts", |table| { table.text("state").nullable().change(); table.soft_deletes(); });
                    schema.drop("gone");
                }"#,
            ],
        );
        assert_eq!(er.tables.len(), 2);
        assert_eq!(columns(&er, "users"), ["id id", "email string", "created_at timestamp?", "updated_at timestamp?"]);
        assert_eq!(columns(&er, "posts"), ["id id", "author_id big_integer", "price decimal", "state text?", "deleted_at timestamp?"]);
        assert_eq!(links(&er), ["posts.author_id > users.id"]);
    }

    #[test]
    fn connects_tables_by_every_relation() {
        let er = er(
            r#"
            #[model] struct User { id: i64, #[has_many] posts: Vec<Post>, #[has_one] profile: Option<Profile>, #[belongs_to_many] roles: Vec<Role>,
                posts_count: Option<i64> }
            #[model] struct Post { id: i64, user_id: i64, parent_id: Option<i64>, #[belongs_to] author: Option<User>, #[belongs_to] parent: Option<Post>,
                #[morph_many(name = "commentable")] comments: Vec<Comment>, #[belongs_to(foreign_key = "user_id")] ghost: Option<Ghost> }
            #[model] struct Profile { id: i64, user_id: i64 }
            #[model] struct Role { id: i64 }
            #[model] struct Comment { id: i64, commentable_type: String, commentable_id: i64, #[morph_to(name = "commentable")] post: Option<Post> }
            "#,
            &[],
        );
        assert_eq!(
            links(&er),
            [
                "posts.user_id > users.id",
                "profiles.user_id > users.id one",
                "role_user.user_id > users.id",
                "role_user.role_id > roles.id",
                "posts.parent_id > posts.id optional",
                "comments.commentable_id > posts.id morph",
            ]
        );
        assert_eq!(columns(&er, "users"), ["id big_integer"], "counts and relations are no columns");
        assert_eq!(er.missing, [("Post.ghost".to_string(), "Ghost".to_string())]);
        let text = mermaid(&er);
        assert!(text.contains("    users ||--o| profiles : user_id\n"), "{text}");
        assert!(text.contains("    posts |o--o{ posts : parent_id\n") && text.contains("    posts ||..o{ comments : commentable_id\n"), "{text}");
        assert!(text.contains("        big_integer user_id FK\n"), "{text}");
    }

    #[test]
    fn a_pivot_with_two_keys_is_many_to_many() {
        let er = er(
            "",
            &[r#"fn up(schema: &mut Schema) {
                schema.create("users", |t| { t.id(); });
                schema.create("roles", |t| { t.id(); });
                schema.create("role_user", |t| {
                    t.foreign_id("role_id").constrained(); t.foreign_id("user_id").constrained(); t.foreign_id("team_id").constrained();
                    t.primary(&["role_id", "user_id"]);
                });
            }"#],
        );
        assert_eq!(links(&er), ["role_user.role_id > roles.id", "role_user.user_id > users.id"]);
        assert_eq!(er.missing, [("role_user.team_id".to_string(), "teams".to_string())]);
    }
}
