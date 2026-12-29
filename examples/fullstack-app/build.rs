// Rebuild when a file is added to migrations/ or app/, so `migrations!()` and
// `file_routes!()` include it.
fn main() {
    println!("cargo:rerun-if-changed=migrations");
    println!("cargo:rerun-if-changed=app");
}
