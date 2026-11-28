//! `migrations!()`: collect the app's migrations at compile time.
//!
//! Every `migrations/<timestamp>_<name>.rs` file (relative to the crate root)
//! is a migration with `pub fn up(schema: &mut Schema)` and
//! `pub fn down(schema: &mut Schema)`. They are compiled into the app (no
//! files are read at runtime) and run in file-name order, which the
//! timestamp prefix keeps chronological.

use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use std::path::PathBuf;
use syn::LitStr;

pub fn expand(input: TokenStream) -> syn::Result<TokenStream> {
    let rel = if input.is_empty() { "migrations".to_string() } else { syn::parse2::<LitStr>(input)?.value() };
    let root = std::env::var("CARGO_MANIFEST_DIR").map(PathBuf::from).unwrap_or_default();
    let dir = root.join(&rel);
    let fail = |msg: String| syn::Error::new(proc_macro2::Span::call_site(), msg);

    let mut files: Vec<(String, PathBuf)> = Vec::new();
    if dir.is_dir() {
        let entries = std::fs::read_dir(&dir).map_err(|e| fail(format!("cannot read {}: {e}", dir.display())))?;
        for e in entries.flatten() {
            let path = e.path();
            let file = e.file_name().to_string_lossy().into_owned();
            if file.ends_with(".sql") {
                return Err(fail(format!(
                    "{rel}/{file}: migrations are Rust files with `up` and `down` functions; \
                     create one with `chy make:migration <name>` and move this SQL into it"
                )));
            }
            if let Some(stem) = file.strip_suffix(".rs") {
                if stem != "mod" {
                    files.push((stem.to_string(), path));
                }
            }
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let mut mods = Vec::new();
    let mut adds = Vec::new();
    for (i, (name, path)) in files.iter().enumerate() {
        let path_str = path.to_string_lossy().replace('\\', "/");
        let m = format_ident!("__chy_migration_{i}");
        mods.push(quote! {
            #[path = #path_str]
            #[allow(clippy::all)]
            mod #m;
        });
        adds.push(quote!(.add(#name, #m::up, #m::down)));
    }

    Ok(quote! {{
        #(#mods)*
        ::chyabrung::db::Migrator::new() #(#adds)*
    }})
}
