//! The program itself, started like `chy diagram` does.

use std::path::Path;
use std::process::Command;

fn start(app: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_chy-diagram")).args(args).current_dir(app).output().unwrap();
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

#[test]
fn draws_the_tables_of_an_app() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path();
    let write = |path: &str, text: &str| {
        std::fs::create_dir_all(app.join(path).parent().unwrap()).unwrap();
        std::fs::write(app.join(path), text).unwrap();
    };
    let (ok, text) = start(app, &["er"]);
    assert!(!ok && text.contains("in the folder of your app"), "{text}");

    write("Cargo.toml", "[package]\nname = \"shop\"\n");
    let (ok, text) = start(app, &["er"]);
    assert!(!ok && text.contains("no tables yet"), "{text}");

    write("migrations/1_users.rs", "pub fn up(schema: &mut Schema) { schema.create(\"users\", |table| { table.id(); }); }");
    write("plugins/reports/migrations/1_reports.rs", "pub fn up(s: &mut Schema) { s.create(\"reports\", |t| { t.foreign_id(\"user_id\").constrained(); }); }");
    write("src/models/post.rs", "#[model] pub struct Post { id: i64, user_id: i64, #[belongs_to] user: Option<User> }\n#[model] pub struct User { id: i64 }");
    let (ok, text) = start(app, &["er", "--no-open"]);
    assert!(ok && text.contains("target/diagrams/er.html"), "{text}");
    let page = std::fs::read_to_string(app.join("target/diagrams/er.html")).unwrap();
    assert!(page.contains("<h1>shop</h1>") && page.contains("3 tables, 2 relations"));

    let (ok, text) = start(app, &["er", "--out", "docs"]);
    assert!(ok, "{text}");
    assert!(std::fs::read_to_string(app.join("docs/er.svg")).unwrap().starts_with("<svg "));
    assert!(std::fs::read_to_string(app.join("docs/er.mmd")).unwrap().contains("users ||--o{ posts : user_id"));

    write("README.md", "keep me");
    assert!(!start(app, &["er", "--out", "README.md"]).0);
    assert_eq!(std::fs::read_to_string(app.join("README.md")).unwrap(), "keep me");
}
