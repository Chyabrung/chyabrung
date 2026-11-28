//! `file_routes!()` — file-based routing from the `app/` directory.
//!
//! Scans `app/` (relative to the crate root) at compile time:
//!
//! | file                         | route / role                      |
//! |------------------------------|-----------------------------------|
//! | `app/page.rs`                | `/`                               |
//! | `app/about/page.rs`          | `/about`                          |
//! | `app/users/[id]/page.rs`     | `/users/{id}`                     |
//! | `app/docs/[...slug]/page.rs` | `/docs/{*slug}`                   |
//! | `app/(marketing)/x/page.rs`  | `/x` (route group, not in URL)    |
//! | `layout.rs`                  | wraps pages in that dir and below |
//! | `loading.rs`                 | streamed while an async page loads|
//! | `error.rs`                   | rendered when a page fails        |
//! | `app/not_found.rs`           | 404 page                          |
//!
//! Folders starting with `_` are private and ignored.

use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use std::path::{Path, PathBuf};
use syn::LitStr;

#[derive(Default)]
struct Dir {
    key: String,
    url: String,
    page: Option<PathBuf>,
    layout: Option<PathBuf>,
    loading: Option<PathBuf>,
    error: Option<PathBuf>,
}

fn sanitize(s: &str) -> String {
    let s: String = s.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' }).collect();
    if s.is_empty() {
        "root".into()
    } else {
        s
    }
}

fn segment(name: &str) -> Option<String> {
    if name.starts_with('(') && name.ends_with(')') {
        return None;
    }
    if let Some(inner) = name.strip_prefix("[...").and_then(|s| s.strip_suffix(']')) {
        return Some(format!("{{*{inner}}}"));
    }
    if let Some(inner) = name.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        return Some(format!("{{{inner}}}"));
    }
    Some(name.to_string())
}

fn scan(dir: &Path, key: String, url: String, out: &mut Vec<Dir>) -> std::io::Result<()> {
    let mut d = Dir { key: key.clone(), url: url.clone(), ..Default::default() };
    let mut subdirs = Vec::new();
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if p.is_dir() {
            if !name.starts_with('_') && !name.starts_with('.') {
                subdirs.push((p, name));
            }
            continue;
        }
        match name.as_str() {
            "page.rs" => d.page = Some(p),
            "layout.rs" => d.layout = Some(p),
            "loading.rs" => d.loading = Some(p),
            "error.rs" => d.error = Some(p),
            _ => {}
        }
    }
    out.push(d);
    for (p, name) in subdirs {
        let child_key = if key.is_empty() { name.clone() } else { format!("{key}/{name}") };
        let child_url = match segment(&name) {
            Some(seg) => format!("{}/{seg}", url.trim_end_matches('/')),
            None => url.clone(),
        };
        scan(&p, child_key, child_url, out)?;
    }
    Ok(())
}

fn path_lit(p: &Path) -> LitStr {
    LitStr::new(&p.to_string_lossy().replace('\\', "/"), proc_macro2::Span::call_site())
}

pub fn expand(input: TokenStream) -> syn::Result<TokenStream> {
    let rel = if input.is_empty() { "app".to_string() } else { syn::parse2::<LitStr>(input)?.value() };
    let root = std::env::var("CARGO_MANIFEST_DIR").map(PathBuf::from).unwrap_or_default().join(&rel);
    if !root.is_dir() {
        return Err(syn::Error::new(
            proc_macro2::Span::call_site(),
            format!("file_routes!: directory `{}` not found (create {rel}/page.rs)", root.display()),
        ));
    }
    let mut dirs = Vec::new();
    scan(&root, String::new(), "/".into(), &mut dirs)
        .map_err(|e| syn::Error::new(proc_macro2::Span::call_site(), format!("file_routes!: {e}")))?;

    let mut mods = Vec::new();
    let mut regs = Vec::new();
    let ui = quote!(::chyabrung::ui);
    let into_any = quote!(#ui::__private::IntoAny::into_any);

    for d in &dirs {
        let san = sanitize(&d.key);
        if let Some(p) = &d.layout {
            let m = format_ident!("__chy_layout_{}", san);
            let lit = path_lit(p);
            let key = &d.key;
            mods.push(quote!(#[path = #lit] #[allow(dead_code)] mod #m;));
            regs.push(quote!(p = p.layout(#key, ::std::sync::Arc::new(|c: #ui::AnyView| #into_any(#m::layout(c))));));
        }
        if let Some(p) = &d.loading {
            let m = format_ident!("__chy_loading_{}", san);
            let lit = path_lit(p);
            let key = &d.key;
            mods.push(quote!(#[path = #lit] #[allow(dead_code)] mod #m;));
            regs.push(quote!(p = p.loading(#key, ::std::sync::Arc::new(|| #into_any(#m::loading())));));
        }
        if let Some(p) = &d.error {
            let m = format_ident!("__chy_error_{}", san);
            let lit = path_lit(p);
            let key = &d.key;
            mods.push(quote!(#[path = #lit] #[allow(dead_code)] mod #m;));
            regs.push(quote!(p = p.error(#key, ::std::sync::Arc::new(|e: #ui::PageError| #into_any(#m::error(e))));));
        }
    }

    let nf = root.join("not_found.rs");
    if nf.is_file() {
        let lit = path_lit(&nf);
        mods.push(quote!(#[path = #lit] #[allow(dead_code)] mod __chy_not_found;));
        regs.push(quote!(p = p.not_found(::std::sync::Arc::new(|| #into_any(__chy_not_found::not_found())));));
    }

    for d in &dirs {
        let Some(p) = &d.page else { continue };
        let src = std::fs::read_to_string(p).unwrap_or_default();
        let m = format_ident!("__chy_page_{}", sanitize(&d.key));
        let lit = path_lit(p);
        mods.push(quote!(#[path = #lit] mod #m;));
        // ancestor dir keys from root to this dir
        let mut chain = vec![String::new()];
        if !d.key.is_empty() {
            let mut acc = String::new();
            for part in d.key.split('/') {
                acc = if acc.is_empty() { part.to_string() } else { format!("{acc}/{part}") };
                chain.push(acc.clone());
            }
        }
        let url = &d.url;
        let is_async = src.contains("async fn page");
        let no_arg = src.contains("fn page()");
        let call = if no_arg { quote!(#m::page()) } else { quote!(#m::page(cx)) };
        let kind = if is_async {
            quote!(#ui::PageFn::Async(::std::sync::Arc::new(|cx: #ui::PageContext| {
                #[allow(unused_variables)]
                let cx = cx;
                ::std::boxed::Box::pin(async move { #call.await.map(|v| #into_any(v)) })
            })))
        } else {
            quote!(#ui::PageFn::Sync(::std::sync::Arc::new(|cx: #ui::PageContext| {
                #[allow(unused_variables)]
                let cx = cx;
                #into_any(#call)
            })))
        };
        let static_params = if src.contains("fn static_params") {
            quote!(::std::option::Option::Some(::std::sync::Arc::new(|| #m::static_params())))
        } else {
            quote!(::std::option::Option::None)
        };
        regs.push(quote! {
            p = p.page(#ui::PageDef {
                path: #url,
                dirs: &[#(#chain),*],
                kind: #kind,
                static_params: #static_params,
            });
        });
    }

    Ok(quote! {
        #(#mods)*

        /// Pages discovered from the `app/` directory by `file_routes!()`.
        pub fn pages() -> #ui::Pages {
            let mut p = #ui::Pages::new();
            #(#regs)*
            p
        }
    })
}
