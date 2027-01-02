//! The program itself, started like a user does.

#[test]
fn starts_and_explains() {
    let dir = tempfile::tempdir().unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_chy")).args(["make:plugin", "Reports"]).current_dir(dir.path()).output().unwrap();
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.code() == Some(1) && text.contains("inside a Chyabrung app"), "{:?} {text}", out.status);
}

#[test]
fn diagrams_are_a_program_of_their_own() {
    let dir = tempfile::tempdir().unwrap();
    let name = format!("chy{}", std::env::consts::EXE_SUFFIX);
    std::fs::copy(env!("CARGO_BIN_EXE_chy"), dir.path().join(&name)).unwrap();
    // Without the folders of PATH, where `chy-diagram` may be installed.
    let out = std::process::Command::new(dir.path().join(&name)).args(["diagram", "er", "--help"]).env("PATH", "").output().unwrap();
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.code() == Some(1) && text.contains("chy add diagram"), "{:?} {text}", out.status);
}

/// `chy` in `dir`: whether it worked, and what it said.
fn chy(dir: &std::path::Path, args: &[&str]) -> (bool, String) {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_chy")).args(args).current_dir(dir).output().unwrap();
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

#[test]
fn makes_nothing_outside_an_app() {
    let dir = tempfile::tempdir().unwrap();
    for args in [
        &["make:model", "Post", "-m"][..],
        &["make:controller", "Post"],
        &["make:migration", "create_posts_table"],
        &["make:middleware", "Admin"],
        &["make:service", "Pay"],
        &["make:job", "Send"],
        &["make:view", "home"],
        &["make:seeder", "users"],
        &["make:search", "posts", "-c", "title"],
        &["make:policy", "Post"],
        &["make:repository", "Post"],
        &["make:lang", "ne"],
        &["key:generate"],
    ] {
        let (worked, said) = chy(dir.path(), args);
        assert!(!worked && said.contains("no Cargo.toml"), "{args:?}: {said}");
    }
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn generators_keep_what_is_there() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path();
    std::fs::create_dir(app.join("src")).unwrap();
    std::fs::write(app.join("Cargo.toml"), "[package]\nname = \"shop\"\n[dependencies]\nchyabrung = { version = \"0.4\", features = [\"postgres\"] }\n[dev-dependencies]\nchyabrung-testing = { version = \"0.4\", features = [\"auth\"] }\n").unwrap();
    std::fs::write(app.join("src/lib.rs"), "pub mod routes;\n\n#[cfg(test)]\nmod tests {\n}\n").unwrap();
    for args in [&["make:model", "Post", "-m"][..], &["make:search", "posts", "-c", "title"], &["make:model", "Author", "-m"]] {
        let (worked, said) = chy(app, args);
        assert!(worked, "{said}");
    }
    assert!(std::fs::read_to_string(app.join("src/lib.rs")).unwrap().starts_with("pub mod routes;\npub mod models;\n\n#[cfg(test)]"));
    let mut migrations: Vec<String> = std::fs::read_dir(app.join("migrations")).unwrap().map(|f| f.unwrap().file_name().to_string_lossy().into_owned()).collect();
    migrations.sort();
    let names: Vec<&str> = migrations.iter().map(|m| &m[15..]).collect();
    assert_eq!(names, ["create_posts_table.rs", "add_search_to_posts.rs", "create_authors_table.rs"]);

    for command in ["make:api-tokens", "make:two-factor"] {
        let (worked, said) = chy(app, &[command]);
        assert!(!worked && said.contains("chy add auth"), "{said}");
    }
    std::fs::write(app.join(".env"), b"SECRET=caf\xe9\n").unwrap();
    let (worked, said) = chy(app, &["key:generate"]);
    assert!(!worked && said.contains("not UTF-8"), "{said}");
    assert_eq!(std::fs::read(app.join(".env")).unwrap(), b"SECRET=caf\xe9\n");
}

#[test]
fn a_response_needs_its_model() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path();
    std::fs::create_dir_all(app.join("src/modules/orders")).unwrap();
    std::fs::write(app.join("Cargo.toml"), "[package]\nname = \"shop\"\n").unwrap();
    std::fs::write(app.join("src/lib.rs"), "pub mod modules;\n").unwrap();
    std::fs::write(app.join("src/modules/orders/model.rs"), "#[model]\npub struct Order {\n    pub id: i64,\n    pub title: String,\n}\n").unwrap();

    let (worked, said) = chy(app, &["make:response", "Nope"]);
    assert!(!worked && said.contains("there is no model `Nope`"), "{said}");
    assert!(!app.join("src/responses").exists());

    let (worked, said) = chy(app, &["make:response", "Order"]);
    assert!(worked, "{said}");
    let made = std::fs::read_to_string(app.join("src/responses/order_resource.rs")).unwrap();
    assert!(made.contains("use crate::modules::orders::Order;") && made.contains("self.title"), "{made}");
}

#[test]
fn adds_features_again_and_again_to_an_app_with_a_checkout() {
    let dir = tempfile::tempdir().unwrap();
    let framework = dir.path().join("checkout/crates/framework");
    std::fs::create_dir_all(framework.join("src")).unwrap();
    std::fs::write(dir.path().join("checkout/Cargo.toml"), "[workspace]\nmembers = [\"crates/framework\"]\n[workspace.package]\nedition = \"2021\"\n").unwrap();
    std::fs::write(framework.join("Cargo.toml"), "[package]\nname = \"chyabrung\"\nversion = \"0.1.0\"\nedition.workspace = true\n[features]\njobs = []\ngraphql = []\nimages = []\n").unwrap();
    std::fs::write(framework.join("src/lib.rs"), "").unwrap();
    let full = std::fs::canonicalize(&framework).unwrap().to_string_lossy().replace('\\', "/").trim_start_matches("//?/").to_string();

    for path in [full.as_str(), "../checkout/crates/framework"] {
        let app = dir.path().join("app");
        std::fs::create_dir_all(app.join("src")).unwrap();
        std::fs::write(app.join("src/lib.rs"), "").unwrap();
        std::fs::write(app.join("Cargo.toml"), format!("[package]\nname = \"shop\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n\n[dependencies]\nchyabrung = {{ path = \"{path}\", features = [] }}\n")).unwrap();
        for feature in ["jobs", "graphql", "images"] {
            let (worked, said) = chy(&app, &["add", feature]);
            assert!(worked, "{path}, {feature}: {said}");
        }
        let manifest = std::fs::read_to_string(app.join("Cargo.toml")).unwrap();
        assert!(manifest.contains(&format!("path = \"{path}\"")) && manifest.contains("\"images\""), "{manifest}");
    }
}

#[test]
fn tenancy_changes_nothing_before_it_knows_how() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path();
    let manifest = "[package]\nname = \"shop\"\n[dependencies]\nchyabrung = { version = \"0.4\" }\n";
    std::fs::write(app.join("Cargo.toml"), manifest).unwrap();
    for (args, why) in [
        (&["add", "tenancy"][..], "chy add tenancy postgres"),
        (&["add", "auth", "--by", "column"], "belongs to tenancy"),
        (&["tenant:create", "acme"], "run `chy add tenancy` first"),
        (&["tenant:create", "a b"], "can't be part of an address"),
        (&["tenant:create", "www"], "choose another name"),
    ] {
        let (worked, said) = chy(app, args);
        assert!(!worked && said.contains(why), "{args:?}: {said}");
    }
    assert_eq!(std::fs::read_to_string(app.join("Cargo.toml")).unwrap(), manifest);

    std::fs::create_dir(app.join("src")).unwrap();
    std::fs::write(app.join("src/lib.rs"), "pub fn app() { App::new().middleware(tenancy(\"example.com\", resolver)) }\n").unwrap();
    let (worked, said) = chy(app, &["add", "tenancy", "--by", "database"]);
    assert!(!worked && said.contains("with a `tenant_id` column already"), "{said}");

    // What belongs to a tenant says so from the start.
    let (worked, said) = chy(app, &["make:resource", "Project", "--fields", "title"]);
    assert!(worked, "{said}");
    let read = |file: &str| std::fs::read_to_string(app.join(file)).unwrap();
    let migration = std::fs::read_dir(app.join("migrations")).unwrap().next().unwrap().unwrap().path();
    assert!(std::fs::read_to_string(migration).unwrap().contains("table.big_integer(\"tenant_id\").index();"));
    assert!(read("src/models/project.rs").contains("pub tenant_id: i64,") && !read("src/requests/project.rs").contains("tenant_id"));
    assert!(read("tests/project.rs").contains(".host(\"acme.localhost\")"));
}
