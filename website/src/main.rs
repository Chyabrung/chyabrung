//! The Chyabrung website.
//!
//! ```sh
//! cd website
//! chy dev             # http://127.0.0.1:2008
//! chy build --static  # the pages as files in dist/site
//! ```

use chyabrung::prelude::*;
use std::path::{Path, PathBuf};
use website::{app, Site};

#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

async fn run() -> Result<()> {
    let docs = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../docs"));
    let app = app(docs.clone());
    let Some(out) = chyabrung::ssg::export_requested() else {
        app.serve().await;
        return Ok(());
    };
    let paths = Site::new(&docs).paths()?;
    let pages = chyabrung::ssg::export(&app.into_service()?, &paths, &out).await?;
    chyabrung::ssg::copy_dir(Path::new(&docs.join("assets")), &out.join("docs/assets"))?;
    println!("exported {} pages to {}", pages.len(), out.display());
    Ok(())
}
