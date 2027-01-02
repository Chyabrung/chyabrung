//! `chy make:policy Post`: a `#[policy]` in `src/policies/`.

use crate::resource::{register_module, Names};
use crate::util::{write_new, CliResult};
use std::path::{Path, PathBuf};

/// What the generated policy is about, read from the app's models.
struct Setup {
    /// The Rust module the model is in: `crate::models`, or one of `crate::modules`.
    module: String,
    /// `src/models/user.rs` exists: check the `User` model instead of the `Identity`.
    user_model: bool,
    /// The model has a `user_id` column, so its owner may change it.
    owned: bool,
}

fn source(n: &Names, setup: &Setup) -> String {
    let (ty, record) = (&n.ty, &n.file);
    let user = if setup.user_model { "User" } else { "Identity" };
    let mut models: Vec<&str> = vec![ty];
    if setup.user_model && ty != "User" {
        models.push("User");
    }
    models.sort_unstable();
    let import = match models.as_slice() {
        [_, _] if setup.module != "crate::models" => format!("use crate::models::User;\nuse {}::{ty};", setup.module),
        [one] if *one == ty => format!("use {}::{ty};", setup.module),
        [one] => format!("use crate::models::{one};"),
        many => format!("use crate::models::{{{}}};", many.join(", ")),
    };
    let rule = match (setup.owned, setup.user_model) {
        (true, true) => Some(format!("{record}.user_id == user.id")),
        (true, false) => Some(format!("{record}.user_id.to_string() == user.id")),
        _ => None,
    };
    // With `User` itself as the record both arguments would be called `user`.
    let record = if record == "user" { "target" } else { record.as_str() };
    let change = |name: &str| match &rule {
        Some(rule) => format!("    pub fn {name}(user: &{user}, {record}: &{ty}) -> bool {{\n        {rule}\n    }}\n"),
        None => format!("    pub fn {name}(_user: &{user}, _{record}: &{ty}) -> bool {{\n        false\n    }}\n"),
    };
    format!(
        r#"{import}
use chyabrung::prelude::*;

pub struct {ty}Policy;

#[policy]
impl {ty}Policy {{
    pub fn view_any(_user: Option<&{user}>) -> bool {{
        true
    }}

    pub fn view(_user: Option<&{user}>, _{record}: &{ty}) -> bool {{
        true
    }}

    pub fn create(_user: &{user}) -> bool {{
        true
    }}

{update}
{delete}}}
"#,
        update = change("update"),
        delete = change("delete"),
    )
}

/// `chy make:policy Post`
pub fn run(name: &str) -> CliResult {
    let base = crate::util::snake(name);
    let n = Names::new(base.strip_suffix("_policy").unwrap_or(&base));
    if n.ty.is_empty() {
        return Err("give the model a name, e.g. `chy make:policy Post`".into());
    }
    crate::util::in_app()?;
    let Some((model, module)) = crate::module::find_model(&n.file) else {
        return Err(format!("there is no model `{0}`; create it with `chy make:model {0}`", n.ty));
    };
    let model_src = std::fs::read_to_string(&model).map_err(|e| format!("{}: {e}", model.display()))?;
    let setup = Setup {
        module,
        user_model: Path::new("src/models/user.rs").exists(),
        owned: model_src.lines().any(|l| l.trim() == "pub user_id: i64,"),
    };
    write_new(&PathBuf::from(format!("src/policies/{}.rs", n.file)), &source(&n, &setup))?;
    register_module(Path::new("src/policies"), &n.file, Some(&format!("{}Policy", n.ty)))?;
    crate::make::declare_mod("policies")?;
    let manifest = std::fs::read_to_string("Cargo.toml").unwrap_or_default();
    if !crate::util::has_feature(&manifest, "auth") {
        println!("  turn auth on with `chy add auth`");
    }
    let user = if setup.user_model { "Auth<User>" } else { "Auth" };
    println!();
    println!("  use it in a handler that takes `user: {user}`:");
    println!("  user.authorize({}Policy::update, &{}).await?;", n.ty, if n.file == "user" { "target" } else { &n.file });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_rules_follow_the_model() {
        let src = source(&Names::new("Post"), &Setup { module: "crate::models".into(), user_model: true, owned: true });
        assert!(src.starts_with("use crate::models::{Post, User};\nuse chyabrung::prelude::*;\n"), "{src}");
        assert!(src.contains("pub fn update(user: &User, post: &Post) -> bool {\n        post.user_id == user.id"), "{src}");
        let src = source(&Names::new("Post"), &Setup { module: "crate::models".into(), user_model: false, owned: true });
        assert!(src.contains("post.user_id.to_string() == user.id"), "{src}");
        let src = source(&Names::new("Tag"), &Setup { module: "crate::models".into(), user_model: false, owned: false });
        assert!(src.contains("pub fn delete(_user: &Identity, _tag: &Tag) -> bool {\n        false"), "{src}");
        let src = source(&Names::new("User"), &Setup { module: "crate::models".into(), user_model: true, owned: false });
        assert!(src.contains("use crate::models::User;") && src.contains("_target: &User"), "{src}");
        assert!(!src.contains("//"));
        let src = source(&Names::new("Order"), &Setup { module: "crate::modules::orders".into(), user_model: true, owned: true });
        assert!(src.starts_with("use crate::models::User;\nuse crate::modules::orders::Order;\n"), "{src}");
    }
}
