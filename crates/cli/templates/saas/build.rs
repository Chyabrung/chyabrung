// Rebuild when a file is added to migrations/, so `migrations!()` includes it.
fn main() {
    println!("cargo:rerun-if-changed=migrations");
}
