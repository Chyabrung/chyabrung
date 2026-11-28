//! `chy make:*` generators.

use crate::util::{pascal, plural, snake, write_new, CliResult};
use std::path::{Path, PathBuf};

fn add_mod(dir: &Path, module: &str) -> CliResult {
    let mod_rs = dir.join("mod.rs");
    let mut content = std::fs::read_to_string(&mod_rs).unwrap_or_default();
    let line = format!("pub mod {module};");
    if !content.lines().any(|l| l.trim() == line) {
        if !content.is_empty() && !content.ends_with('\n') {
            content.push('\n');
        }
        content.push_str(&line);
        content.push('\n');
        std::fs::write(&mod_rs, content).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Append `line` to `dir/mod.rs` unless it is already there.
fn add_line(dir: &Path, line: &str) -> CliResult {
    let mod_rs = dir.join("mod.rs");
    let mut content = std::fs::read_to_string(&mod_rs).unwrap_or_default();
    if !content.lines().any(|l| l.trim() == line) {
        if !content.is_empty() && !content.ends_with('\n') {
            content.push('\n');
        }
        content.push_str(line);
        content.push('\n');
        std::fs::write(&mod_rs, content).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Remind the user to declare `mod <folder>;` if neither `src/lib.rs` nor `src/main.rs` does.
fn hint_mod_declared(folder: &str) {
    let declared = ["src/lib.rs", "src/main.rs"].iter().any(|f| {
        std::fs::read_to_string(f)
            .map(|s| s.lines().any(|l| l.trim().trim_start_matches("pub ").starts_with(&format!("mod {folder};"))))
            .unwrap_or(false)
    });
    if !declared {
        println!("  add `pub mod {folder};` to src/lib.rs (or `mod {folder};` to src/main.rs)");
    }
}

/// `chy make:model Comment [--fields "body:text,post_id:int"] [--migration]`:
/// the model, and with `--migration` the migration that creates its table.
pub fn model(name: &str, fields: Option<&str>, with_migration: bool) -> CliResult {
    let n = crate::resource::Names::new(name);
    if n.ty.is_empty() {
        return Err("give the model a name, e.g. `chy make:model Comment`".into());
    }
    let fields = match fields {
        Some(spec) => crate::resource::parse_fields(Some(spec))?,
        None => Vec::new(),
    };
    write_new(&PathBuf::from(format!("src/models/{}.rs", n.file)), &crate::resource::model_source(&n, &fields))?;
    crate::resource::register_module(Path::new("src/models"), &n.file, Some(&n.ty))?;
    hint_mod_declared("models");
    if with_migration {
        let ts = chrono::Utc::now().format("%Y%m%d%H%M%S");
        let base = format!("{ts}_create_{}_table", n.table);
        write_new(&PathBuf::from(format!("migrations/{base}.rs")), &crate::resource::migration_rs(&n, &fields))?;
        crate::resource::rebuild_migrations();
    } else if !fields.is_empty() {
        println!("  add `--migration` to also create the `{}` table", n.table);
    }
    Ok(())
}

/// `chy make:controller PostController`
pub fn controller(name: &str) -> CliResult {
    let base = snake(name).trim_end_matches("_controller").to_string();
    let file = format!("{base}_controller");
    let ty = format!("{}Controller", pascal(&base));
    let table = plural(&base);
    let src = format!(
        r#"use chyabrung::prelude::*;

pub struct {ty};

#[controller]
impl {ty} {{
    async fn index(db: Db) -> Result<Json<Vec<serde_json::Value>>> {{
        Ok(Json(db.table("{table}").order_by_desc("id").get().await?))
    }}

    async fn store(db: Db, Json(input): Json<serde_json::Value>) -> Result<Created<serde_json::Value>> {{
        let id = db.table("{table}").insert_get_id(&input).await?;
        Ok(Created(db.table("{table}").find(id).await?))
    }}

    async fn show(db: Db, Path(id): Path<i64>) -> Result<Json<serde_json::Value>> {{
        Ok(Json(db.table("{table}").find(id).await?))
    }}

    async fn update(db: Db, Path(id): Path<i64>, Json(input): Json<serde_json::Value>) -> Result<Json<serde_json::Value>> {{
        db.table("{table}").where_("id", id).update(&input).await?;
        Ok(Json(db.table("{table}").find(id).await?))
    }}

    async fn destroy(db: Db, Path(id): Path<i64>) -> Result<NoContent> {{
        if db.table("{table}").where_("id", id).delete().await? == 0 {{
            return Err(Error::not_found("Not found"));
        }}
        Ok(NoContent)
    }}
}}
"#
    );
    write_new(&PathBuf::from(format!("src/controllers/{file}.rs")), &src)?;
    add_mod(Path::new("src/controllers"), &file)?;
    add_line(Path::new("src/controllers"), &format!("pub use {file}::{ty};"))?;
    hint_mod_declared("controllers");
    println!("  next: add `route.resource(\"/{table}\", {ty});` to `routes` in src/routes/api.rs");
    Ok(())
}

/// `chy make:migration create_posts_table` → returns the base name.
pub fn migration(name: &str) -> CliResult<String> {
    let ts = chrono::Utc::now().format("%Y%m%d%H%M%S");
    let base = format!("{ts}_{}", snake(name));
    write_new(&PathBuf::from(format!("migrations/{base}.rs")), &migration_rs(name))?;
    crate::resource::rebuild_migrations();
    Ok(base)
}

/// A schema-builder migration (`up` / `down`) for a migration name:
/// `create_posts_table`, `add_bio_to_users_table`, or anything else.
pub fn migration_rs(name: &str) -> String {
    let n = snake(name);
    let header = "use chyabrung::db::Schema;\n";
    if let Some(table) = n.strip_prefix("create_").and_then(|s| s.strip_suffix("_table")) {
        return format!(
            r#"{header}
pub fn up(schema: &mut Schema) {{
    schema.create("{table}", |table| {{
        table.id();
        table.string("name");
        table.timestamps();
    }});
}}

pub fn down(schema: &mut Schema) {{
    schema.drop_if_exists("{table}");
}}
"#
        );
    }
    if let Some((cols, table)) = n.strip_prefix("add_").and_then(|s| s.strip_suffix("_table")).and_then(|s| s.rsplit_once("_to_")) {
        let col = cols.split("_and_").next().unwrap_or(cols);
        return format!(
            r#"{header}
pub fn up(schema: &mut Schema) {{
    schema.alter("{table}", |table| {{
        table.string("{col}").nullable();
    }});
}}

pub fn down(schema: &mut Schema) {{
    schema.alter("{table}", |table| {{
        table.drop_column("{col}");
    }});
}}
"#
        );
    }
    format!(
        r#"{header}
pub fn up(schema: &mut Schema) {{
    let _ = schema;
}}

pub fn down(schema: &mut Schema) {{
    let _ = schema;
}}
"#
    )
}

/// `chy make:middleware EnsureAdmin`
pub fn middleware(name: &str) -> CliResult {
    let file = snake(name);
    let src = format!(
        r#"use chyabrung::prelude::*;

pub async fn {file}(req: Request, next: Next) -> Response {{
    let res = next(req).await;
    res
}}
"#
    );
    write_new(&PathBuf::from(format!("src/middleware/{file}.rs")), &src)?;
    add_mod(Path::new("src/middleware"), &file)?;
    hint_mod_declared("middleware");
    Ok(())
}

/// `chy make:job SendWelcomeEmail`
pub fn job(name: &str) -> CliResult {
    let file = snake(name);
    let ty = pascal(name);
    let src = format!(
        r#"use chyabrung::prelude::*;

#[derive(Debug, Serialize, Deserialize)]
pub struct {ty} {{
    pub id: i64,
}}

#[async_trait]
impl Job for {ty} {{
    const NAME: &'static str = "{file}";

    async fn handle(&self, _ctx: &JobContext) -> Result<()> {{
        tracing::info!("running {file} for {{}}", self.id);
        Ok(())
    }}
}}
"#
    );
    write_new(&PathBuf::from(format!("src/jobs/{file}.rs")), &src)?;
    add_mod(Path::new("src/jobs"), &file)?;
    hint_mod_declared("jobs");
    Ok(())
}

/// `chy make:page blog/[slug]`
pub fn page(path: &str) -> CliResult {
    let clean = path.trim_matches('/');
    let dynamic = clean.contains('[');
    let src = if dynamic {
        "use chyabrung::prelude::*;\nuse chyabrung::ui::prelude::*;\n\npub async fn page(cx: PageContext) -> Result<impl IntoView> {\n    let params: serde_json::Value = cx.params()?;\n    Ok(view! { <h1>\"Params: \" {params.to_string()}</h1> })\n}\n".to_string()
    } else {
        format!(
            "use chyabrung::ui::prelude::*;\n\npub fn page(cx: PageContext) -> impl IntoView {{\n    cx.title(\"{clean}\");\n    view! {{ <h1>\"{clean}\"</h1> }}\n}}\n"
        )
    };
    let file = if clean.is_empty() { PathBuf::from("app/page.rs") } else { PathBuf::from(format!("app/{clean}/page.rs")) };
    write_new(&file, &src)?;
    println!("  `file_routes!()` picks it up on the next build (touch src/main.rs if needed)");
    Ok(())
}

/// `chy make:seeder users`
pub fn seeder(name: &str) -> CliResult {
    let n = snake(name);
    write_new(
        &PathBuf::from(format!("database/seeds/{n}.sql")),
        &format!("-- Seed data for {n}\n-- INSERT INTO {n} (name) VALUES ('example');\n"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_and_migration_templates() {
        let rs = migration_rs("create_blog_posts_table");
        assert!(rs.contains("schema.create(\"blog_posts\", |table| {"));
        assert!(rs.contains("schema.drop_if_exists(\"blog_posts\")"));
        let rs = migration_rs("add_bio_to_users_table");
        assert!(rs.contains("schema.alter(\"users\"") && rs.contains("table.string(\"bio\").nullable()") && rs.contains("table.drop_column(\"bio\")"));
        assert!(migration_rs("tweak_things").contains("pub fn up(schema: &mut Schema)"));
    }
}

/// The migration for a full-text search index (the schema builder writes the
/// right index for whichever database runs it).
pub fn search_migration_rs(table: &str, columns: &[&str]) -> CliResult<String> {
    if columns.is_empty() {
        return Err("give the columns to search: `chy make:search posts --columns title,body`".into());
    }
    if let Some(bad) = columns.iter().find(|c| !c.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_')) {
        return Err(format!("`{bad}` is not a column name"));
    }
    let cols = columns.iter().map(|c| format!("\"{c}\"")).collect::<Vec<_>>().join(", ");
    Ok(format!(
        r#"use chyabrung::db::Schema;

pub fn up(schema: &mut Schema) {{
    schema.search_index("{table}", &[{cols}]);
}}

pub fn down(schema: &mut Schema) {{
    schema.drop_search_index("{table}");
}}
"#
    ))
}

/// `chy make:search posts --columns title,body`: a migration that creates the
/// full-text search index.
pub fn search(table: &str, columns: &str) -> CliResult {
    let table = snake(table);
    let cols: Vec<&str> = columns.split(',').map(str::trim).filter(|c| !c.is_empty()).collect();
    let src = search_migration_rs(&table, &cols)?;
    let ts = chrono::Utc::now().format("%Y%m%d%H%M%S");
    write_new(&PathBuf::from(format!("migrations/{ts}_add_search_to_{table}.rs")), &src)?;
    crate::resource::rebuild_migrations();
    println!("  next: add `searchable = \"{}\"` to the model's #[model(...)] and run `chy migrate`", cols.join(", "));
    Ok(())
}

#[cfg(test)]
mod search_tests {
    #[test]
    fn search_migration() {
        let rs = super::search_migration_rs("posts", &["title", "body"]).unwrap();
        assert!(rs.contains("schema.search_index(\"posts\", &[\"title\", \"body\"]);"));
        assert!(rs.contains("schema.drop_search_index(\"posts\");"));
        assert!(super::search_migration_rs("posts", &[]).is_err());
        assert!(super::search_migration_rs("posts", &["title; DROP"]).is_err());
    }
}
