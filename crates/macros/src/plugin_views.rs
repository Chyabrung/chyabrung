//! `plugin::views!()`: put the views of a plugin into its crate.

use proc_macro2::TokenStream;
use quote::quote;
use std::path::{Path, PathBuf};
use syn::LitStr;

pub fn expand(input: TokenStream) -> syn::Result<TokenStream> {
    let rel = if input.is_empty() { "views".to_string() } else { syn::parse2::<LitStr>(input)?.value() };
    let root = std::env::var("CARGO_MANIFEST_DIR").map(PathBuf::from).unwrap_or_default().join(&rel);
    let fail = |msg: String| syn::Error::new(proc_macro2::Span::call_site(), msg);
    if !root.is_dir() {
        return Err(fail(format!("there is no folder {rel}/ in this crate: make it, and a view in it such as {rel}/index.chy.rs")));
    }
    let mut files = Vec::new();
    collect(&root, &root, &mut files).map_err(|e| fail(format!("cannot read {}: {e}", root.display())))?;
    files.sort();
    let views = files.iter().map(|(name, path)| quote!((#name, ::core::include_str!(#path))));
    Ok(quote!({
        const VIEWS: &[(&str, &str)] = &[#(#views),*];
        VIEWS
    }))
}

fn collect(root: &Path, dir: &Path, out: &mut Vec<(String, String)>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            collect(root, &path, out)?;
            continue;
        }
        let slashes = |p: &Path| p.to_string_lossy().replace('\\', "/");
        let name = slashes(path.strip_prefix(root).unwrap_or(&path));
        if let Some(name) = name.strip_suffix(".chy.rs") {
            out.push((name.replace('/', "."), slashes(&path)));
        }
    }
    Ok(())
}
