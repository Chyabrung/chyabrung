//! `chy build`: compressed copies of the files in `public/` and `dist/rust/`,
//! made once with the best compression instead of while visitors wait.

use crate::util::{ok, step, CliResult};
use chyabrung_core::optimize::{compressible, fingerprint, Effort, Encoding, COMPRESSED_DIR, MIN_SIZE};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

fn all_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for path in entries.flatten().map(|e| e.path()) {
        if path.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')) {
            continue;
        }
        if path.is_dir() {
            all_files(&path, out);
        } else {
            out.push(path);
        }
    }
}

/// Size before and after, in bytes.
#[derive(Default)]
struct Saved {
    before: AtomicUsize,
    after: AtomicUsize,
}

/// Compress one file unless that was done before. Returns the names of its copies.
fn compress(file: &Path, out: &Path, saved: &Saved) -> CliResult<Vec<String>> {
    let fail = |e: std::io::Error| format!("cannot compress {}: {e}", file.display());
    let data = std::fs::read(file).map_err(fail)?;
    if data.len() < MIN_SIZE {
        return Ok(Vec::new());
    }
    let version = fingerprint(&data);
    let mut names = Vec::new();
    for encoding in [Encoding::Brotli, Encoding::Gzip] {
        let name = format!("{version}.{}", encoding.name());
        let copy = out.join(&name);
        let size = match std::fs::metadata(&copy) {
            Ok(m) => m.len() as usize,
            Err(_) => {
                let small = encoding.compress(&data, Effort::Best).map_err(fail)?;
                // Written whole and then renamed, so nobody reads half a file.
                let part = out.join(format!("{name}.part"));
                std::fs::write(&part, &small).and_then(|()| std::fs::rename(&part, &copy)).map_err(fail)?;
                small.len()
            }
        };
        if encoding == Encoding::Brotli {
            saved.before.fetch_add(data.len(), Ordering::Relaxed);
            saved.after.fetch_add(size, Ordering::Relaxed);
        }
        names.push(name);
    }
    Ok(names)
}

/// Compress the files of `dirs` into `out` and remove copies of older versions.
fn compress_into(dirs: &[&str], out: &Path) -> CliResult<(usize, usize, usize)> {
    let mut files = Vec::new();
    for dir in dirs {
        all_files(Path::new(dir), &mut files);
    }
    files.retain(|f| compressible(chyabrung_core::static_files::content_type(f).as_ref()));
    if files.is_empty() {
        return Ok((0, 0, 0));
    }
    std::fs::create_dir_all(out).map_err(|e| format!("cannot create {}: {e}", out.display()))?;
    let (next, saved, results) = (AtomicUsize::new(0), Saved::default(), Mutex::new(Vec::new()));
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().div_ceil(2)).min(files.len());
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                while let Some(file) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let done = compress(file, out, &saved);
                    results.lock().unwrap_or_else(|e| e.into_inner()).push(done);
                }
            });
        }
    });
    let mut current = HashSet::new();
    for names in results.into_inner().unwrap_or_else(|e| e.into_inner()) {
        current.extend(names?);
    }
    for old in std::fs::read_dir(out).map_err(|e| e.to_string())?.flatten() {
        let name = old.file_name().to_string_lossy().into_owned();
        if !current.contains(&name) && (name.ends_with(".br") || name.ends_with(".gzip")) {
            let _ = std::fs::remove_file(old.path());
        }
    }
    Ok((current.len() / 2, saved.before.into_inner(), saved.after.into_inner()))
}

/// Compress the app's files for production.
pub fn build() -> CliResult {
    step("compressing files");
    let (files, before, after) = compress_into(&["public", chyabrung_core::rust_script::OUT_DIR, chyabrung_core::react::OUT_DIR], Path::new(COMPRESSED_DIR))?;
    match files {
        0 => ok("nothing to compress"),
        _ => ok(&format!("{files} file{}: {} KB → {} KB", if files == 1 { "" } else { "s" }, before.div_ceil(1024), after.div_ceil(1024))),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compresses_and_cleans_up() {
        let tmp = tempfile::tempdir().unwrap();
        let (public, out) = (tmp.path().join("public"), tmp.path().join("out"));
        std::fs::create_dir_all(public.join("css")).unwrap();
        let css = public.join("css/app.css");
        std::fs::write(&css, "a{color:red}".repeat(300)).unwrap();
        std::fs::write(public.join("photo.png"), vec![0u8; 5000]).unwrap();
        std::fs::write(public.join("tiny.js"), "1").unwrap();
        let run = || compress_into(&[public.to_str().unwrap()], &out).unwrap();
        let (files, before, after) = run();
        assert_eq!((files, before), (1, 3600));
        assert!(after < 100);
        let copy = |text: String| out.join(format!("{}.br", fingerprint(text.as_bytes())));
        assert!(copy("a{color:red}".repeat(300)).is_file());

        std::fs::write(&css, "b{color:red}".repeat(300)).unwrap();
        run();
        assert!(copy("b{color:red}".repeat(300)).is_file());
        assert!(!copy("a{color:red}".repeat(300)).exists());
    }
}
