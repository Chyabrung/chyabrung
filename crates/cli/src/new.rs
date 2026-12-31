//! `chy new <app>`

use crate::util::{ok, step, CliResult};
use include_dir::{include_dir, Dir};
use std::path::{Path, PathBuf};

/// The files of a new app.
static STARTER: Dir<'_> = include_dir!("$CARGO_MANIFEST_DIR/starter");

/// The `chyabrung` features a new app starts with.
const FEATURES: &str = "\"postgres\", \"auth\"";

/// Root of a local Chyabrung checkout (explicit, or the one this CLI was built from).
fn local_root(explicit: Option<&str>) -> Option<PathBuf> {
    let candidate = match explicit {
        Some(p) => PathBuf::from(p),
        None => Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."),
    };
    let candidate = std::fs::canonicalize(&candidate).unwrap_or(candidate);
    candidate.join("crates/framework/Cargo.toml").is_file().then_some(candidate)
}

fn norm(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    s.strip_prefix("//?/").map(str::to_owned).unwrap_or(s)
}

/// `(chyabrung dependency line, chyabrung-testing dependency line)`.
fn dependencies(explicit: Option<&str>, features: &str, testing_features: &str) -> (String, String) {
    match local_root(explicit) {
        Some(root) => (
            format!("chyabrung = {{ path = \"{}\", features = [{features}] }}", norm(&root.join("crates/framework"))),
            format!("chyabrung-testing = {{ path = \"{}\", features = [{testing_features}] }}", norm(&root.join("crates/testing"))),
        ),
        None => (
            format!("chyabrung = {{ version = \"0.4\", features = [{features}] }}"),
            format!("chyabrung-testing = {{ version = \"0.4\", features = [{testing_features}] }}"),
        ),
    }
}

/// Render placeholders.
pub fn render(content: &str, name: &str, dep: &str, testing_dep: &str, key: &str) -> String {
    content
        .replace("{{app_name}}", name)
        .replace("{{crate_name}}", &name.replace('-', "_"))
        .replace("{{chyabrung_dep}}", dep)
        .replace("{{testing_dep}}", testing_dep)
        .replace("{{app_key}}", key)
}

fn extract(dir: &Dir<'_>, out: &Path, vars: &dyn Fn(&str) -> String) -> CliResult {
    for f in dir.files() {
        let mut target = out.join(f.path());
        let fname = target.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        if let Some(stripped) = fname.strip_suffix(".tmpl") {
            target.set_file_name(stripped);
        }
        if fname == "env.example" {
            // `.env` holds this machine's settings and the new APP_KEY (never committed).
            // `.env.example` lists the same settings with an empty APP_KEY, for the repository.
            let example = target.with_file_name(".env.example");
            if let Some(parent) = example.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            let text = f.contents_utf8().unwrap_or_default().replace("{{app_key}}", "");
            std::fs::write(&example, vars(&text)).map_err(|e| format!("cannot write {}: {e}", example.display()))?;
            target.set_file_name(".env");
        }
        if fname == "gitignore" {
            target.set_file_name(".gitignore");
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        match f.contents_utf8() {
            Some(text) => std::fs::write(&target, vars(text)),
            None => std::fs::write(&target, f.contents()),
        }
        .map_err(|e| format!("cannot write {}: {e}", target.display()))?;
    }
    for d in dir.dirs() {
        extract(d, out, vars)?;
    }
    Ok(())
}

/// Create a new project.
pub fn run(name: &str, chyabrung_path: Option<&str>) -> CliResult {
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err("app names may only contain letters, digits, `-` and `_`".into());
    }
    let out = Path::new(name);
    if out.exists() {
        return Err(format!("directory `{name}` already exists"));
    }
    step(&format!("creating `{name}`"));
    let (dep, testing_dep) = dependencies(chyabrung_path, FEATURES, "\"db\", \"auth\"");
    let key = crate::util::new_key();
    extract(&STARTER, out, &|text| render(text, name, &dep, &testing_dep, &key))?;
    crate::ui::add_ui(out)?;
    ok(&format!("created {name}/"));
    println!(
        "\n  Next steps:\n\n    cd {name}\n    # set DB_USERNAME and DB_PASSWORD of your PostgreSQL server in .env\n    chy dev\n\n  Then open http://127.0.0.1:2007\n"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_placeholders() {
        let s = render("name={{app_name}} crate={{crate_name}} {{chyabrung_dep}}", "my-app", "dep", "t", "k");
        assert_eq!(s, "name=my-app crate=my_app dep");
    }

    #[test]
    fn writes_a_new_app() {
        let d = tempfile::tempdir().unwrap();
        let out = d.path().join("demo-app");
        extract(&STARTER, &out, &|text| render(text, "demo-app", "chyabrung = \"0.1\"", "chyabrung-testing = \"0.1\"", "k")).unwrap();
        let read = |name: &str| std::fs::read_to_string(out.join(name)).unwrap_or_else(|e| panic!("{name}: {e}")).replace("\r\n", "\n");
        let (env, example) = (read(".env"), read(".env.example"));
        assert!(env.lines().any(|l| l == "APP_KEY=k"), ".env gets the new key");
        assert_eq!(env.replace("APP_KEY=k", "APP_KEY="), example, "same settings in both, without the key");
        assert!(env.contains("DB_CONNECTION=pgsql\n") && env.contains("DB_DATABASE=demo_app\n"), "PostgreSQL settings");
        assert!(FEATURES.contains("postgres"), "PostgreSQL driver");
        assert!(read(".gitignore").contains(".env\n"));
        assert!(read("src/main.rs").contains("demo_app::app(db, key)"));
        assert!(read("migrations/20260101000000_create_users_table.rs").contains("\"users\""));
        assert!(read("migrations/20260101000001_create_sessions_table.rs").contains(r#"string("user_id")"#));
        assert!(read("src/models/mod.rs").contains("pub use user::User;"));
        let cargo = read("Cargo.toml");
        assert!(cargo.contains("name = \"demo-app\"") && !cargo.contains("{{"), "{cargo}");
    }
}
