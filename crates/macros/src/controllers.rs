//! `controllers!()`: the routes of every `#[controller(resource = "/posts")]`
//! in a folder, found while compiling.
//!
//! A new file needs `pub mod x;` in its folder's `mod.rs`, which compiles the
//! crate again, so this never works with an old list.

use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use std::path::{Path, PathBuf};
use syn::{Item, LitStr, UseTree};

struct Found {
    /// The file, for messages.
    file: String,
    /// The controller's type, from the crate root: `["controllers", "PostController"]`.
    path: Vec<String>,
    address: LitStr,
    cfgs: Vec<syn::Attribute>,
}

pub fn expand(input: TokenStream) -> syn::Result<TokenStream> {
    let rel = if input.is_empty() { "src/controllers".to_string() } else { syn::parse2::<LitStr>(input)?.value() };
    let root = std::env::var("CARGO_MANIFEST_DIR").map(PathBuf::from).unwrap_or_default();
    let found = collect(&root, rel.trim_end_matches('/')).map_err(|msg| syn::Error::new(proc_macro2::Span::call_site(), msg))?;
    let adds = found.iter().map(|f| {
        let path = f.path.iter().map(|s| syn::parse_str::<syn::Ident>(s).unwrap_or_else(|_| format_ident!("r#{s}")));
        // The text only: its place in the other file means nothing here.
        let address = f.address.value();
        let cfgs = &f.cfgs;
        quote!(#(#cfgs)* { route.resource(#address, crate #(::#path)*); })
    });
    Ok(quote!(|route: &mut ::chyabrung::Route| { #(#adds)* }))
}

fn collect(root: &Path, rel: &str) -> Result<Vec<Found>, String> {
    let modules: Vec<String> = match rel.strip_prefix("src/") {
        Some(inside) if !inside.is_empty() && !inside.contains("..") => inside.split('/').map(str::to_owned).collect(),
        _ => return Err(format!("`{rel}`: name a folder inside `src`, like `controllers!(\"src/controllers\")`")),
    };
    if !root.join(rel).is_dir() {
        return Err(format!("there is no folder `{rel}`; `chy make:controller Post` makes the first controller"));
    }
    let mut found = Vec::new();
    scan(root, &modules, &mut found)?;
    if found.is_empty() {
        return Err(format!("no controller in `{rel}` names its address; write `#[controller(resource = \"/posts\")]` above its `impl`"));
    }
    for (i, f) in found.iter().enumerate() {
        if let Some(twin) = found[..i].iter().find(|o| o.cfgs.is_empty() && f.cfgs.is_empty() && o.address.value() == f.address.value()) {
            return Err(format!("{} and {} both use the address `{}`", twin.file, f.file, f.address.value()));
        }
    }
    Ok(found)
}

/// Read the files of a module's folder, in the order of their names.
fn scan(root: &Path, modules: &[String], found: &mut Vec<Found>) -> Result<(), String> {
    let rel = format!("src/{}", modules.join("/"));
    let entries = std::fs::read_dir(root.join(&rel)).map_err(|e| format!("cannot read {rel}: {e}"))?;
    let mut entries: Vec<(String, bool)> =
        entries.flatten().map(|e| (e.file_name().to_string_lossy().into_owned(), e.path().is_dir())).collect();
    entries.sort();
    let door = door(root, modules);
    for (name, is_dir) in entries {
        let mut inside = modules.to_vec();
        if is_dir {
            inside.push(name);
            scan(root, &inside, found)?;
            continue;
        }
        let Some(stem) = name.strip_suffix(".rs") else { continue };
        if stem != "mod" {
            inside.push(stem.to_string());
        }
        let file = format!("{rel}/{name}");
        // A file with a syntax error gets a better message from the compiler.
        let Some(items) = read(&root.join(&file)) else { continue };
        for (ty, address, cfgs) in controllers(&items) {
            let mut path = inside.clone();
            if stem != "mod" {
                let declared = door.iter().flatten().any(|i| matches!(i, Item::Mod(m) if m.ident == stem));
                if door.is_some() && !declared {
                    return Err(format!("{file} is not part of the app yet; add `pub mod {stem};` to {rel}/mod.rs"));
                }
                // `mod post; pub use post::PostController;` shows only the type.
                if door.iter().flatten().any(|i| matches!(i, Item::Use(u) if shows(&u.tree, stem, &ty))) {
                    path.pop();
                }
            }
            path.push(ty);
            found.push(Found { file: file.clone(), path, address, cfgs });
        }
    }
    Ok(())
}

/// The file that declares the modules of a folder.
fn door(root: &Path, modules: &[String]) -> Option<Vec<Item>> {
    let folder = root.join("src").join(modules.join("/"));
    read(&folder.join("mod.rs")).or_else(|| read(&folder.with_extension("rs")))
}

fn read(path: &Path) -> Option<Vec<Item>> {
    Some(syn::parse_file(&std::fs::read_to_string(path).ok()?).ok()?.items)
}

/// Whether `pub use` shows `module::ty` under its own name.
fn shows(tree: &UseTree, module: &str, ty: &str) -> bool {
    fn names(tree: &UseTree, ty: &str) -> bool {
        match tree {
            UseTree::Name(n) => n.ident == ty,
            UseTree::Glob(_) => true,
            UseTree::Group(g) => g.items.iter().any(|t| names(t, ty)),
            _ => false,
        }
    }
    match tree {
        UseTree::Path(p) if p.ident == "self" => shows(&p.tree, module, ty),
        UseTree::Path(p) => p.ident == module && names(&p.tree, ty),
        UseTree::Group(g) => g.items.iter().any(|t| shows(t, module, ty)),
        _ => false,
    }
}

fn controllers(items: &[Item]) -> Vec<(String, LitStr, Vec<syn::Attribute>)> {
    items
        .iter()
        .filter_map(|item| {
            let Item::Impl(i) = item else { return None };
            let attr = i.attrs.iter().find(|a| a.path().segments.last().is_some_and(|s| s.ident == "controller"))?;
            let address = crate::controller::resource_path(attr)?;
            let syn::Type::Path(ty) = &*i.self_ty else { return None };
            let cfgs = i.attrs.iter().filter(|a| a.path().is_ident("cfg")).cloned().collect();
            Some((ty.path.segments.last()?.ident.to_string(), address, cfgs))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (file, source) in files {
            let path = dir.path().join("src").join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, source).unwrap();
        }
        dir
    }

    fn controller(ty: &str, options: &str) -> String {
        format!("pub struct {ty};\n#[controller{options}]\nimpl {ty} {{ async fn index() {{}} }}")
    }

    #[test]
    fn finds_controllers_where_the_app_can_reach_them() {
        let dir = app(&[
            ("controllers/mod.rs", "pub mod a;\npub mod b;\nmod c;\npub mod admin;\npub use a::A;\npub use self::{c::*};"),
            ("controllers/a.rs", &controller("A", "(resource = \"/a\")")),
            ("controllers/b.rs", &controller("B", "(tag = \"Bees\", resource = \"/b\")")),
            ("controllers/c.rs", &controller("C", "(resource = \"/c\")")),
            ("controllers/plain.rs", &controller("Plain", "")),
            ("controllers/admin.rs", "pub mod d;"),
            ("controllers/admin/d.rs", &controller("D", "(resource = \"/d\")")),
        ]);
        let found = collect(dir.path(), "src/controllers").unwrap();
        let list: Vec<(String, String)> = found.iter().map(|f| (f.address.value(), f.path.join("::"))).collect();
        let wanted = [("/a", "controllers::A"), ("/d", "controllers::admin::d::D"), ("/b", "controllers::b::B"), ("/c", "controllers::C")];
        assert_eq!(list, wanted.map(|(a, p)| (a.to_string(), p.to_string())));
        assert_eq!(collect(dir.path(), "src/controllers/admin").unwrap().len(), 1);
    }

    #[test]
    fn explains_mistakes() {
        let a = controller("A", "(resource = \"/a\")");
        let error = |files: &[(&str, &str)]| collect(app(files).path(), "src/controllers").err().unwrap();
        assert!(error(&[("lib.rs", "")]).contains("no folder"));
        assert!(error(&[("controllers/mod.rs", "")]).contains("names its address"));
        assert!(error(&[("controllers/mod.rs", ""), ("controllers/a.rs", &a)]).contains("add `pub mod a;`"));
        assert!(error(&[("controllers/mod.rs", "pub mod a; pub mod b;"), ("controllers/a.rs", &a), ("controllers/b.rs", &a)]).contains("both use"));
        assert!(collect(Path::new("."), "src/../x").err().unwrap().contains("inside `src`"));
    }
}
