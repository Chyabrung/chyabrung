//! `chy make:module Orders`: everything about one subject in one folder.
//! `chy make:repository Post`: the queries of one model in one place.

use crate::make::declare_mod;
use crate::resource::{self, register_module, FieldSpec, Names};
use crate::util::{check_name, in_app, ok, package_name, rust_name, snake, write_new, CliResult};
use chyabrung_core::str::Str;
use std::path::{Path, PathBuf};

/// The file of a model and the path of its Rust module, in `src/models/` or
/// in a folder of `src/modules/`.
pub fn find_model(file: &str) -> Option<(PathBuf, String)> {
    let table = Names::new(file).table;
    let places = [
        (format!("src/models/{file}.rs"), "crate::models".to_string()),
        (format!("src/modules/{table}/model.rs"), format!("crate::modules::{}", rust_name(&table))),
    ];
    places.into_iter().map(|(path, module)| (PathBuf::from(path), module)).find(|(path, _)| path.is_file())
}

/// Add `.state(value)` to the app in `src/lib.rs`, after the other ones.
/// `None` when there is no `App::new()` on a line of its own.
fn add_state(source: &str, value: &str) -> Option<String> {
    let line = format!(".state({value})");
    if source.contains(&line) {
        return Some(source.to_string());
    }
    let mut lines: Vec<String> = source.lines().map(str::to_owned).collect();
    let start = lines.iter().position(|l| l.trim_start().starts_with("pub fn app("))?;
    let app = start + lines[start..].iter().position(|l| l.trim_end().ends_with("App::new()"))?;
    let end = app + lines[app..].iter().position(|l| l.trim_end() == "}")?;
    let whole = |l: &&String| l.trim_start().starts_with(".state(") && l.matches('(').count() == l.matches(')').count();
    let last = lines[app..end].iter().rposition(|l| whole(&l)).map_or(app, |i| app + i);
    let indent: String = lines.get(app + 1)?.chars().take_while(|c| c.is_whitespace()).collect();
    lines.insert(last + 1, format!("{indent}{line}"));
    Some(lines.join("\n") + "\n")
}

/// Register `value` with the app, or say how.
pub fn register_state(value: &str) -> CliResult {
    let file = Path::new("src/lib.rs");
    let source = std::fs::read_to_string(file).unwrap_or_default();
    match add_state(&source, value) {
        Some(new) if new != source => {
            std::fs::write(file, new).map_err(|e| format!("src/lib.rs: {e}"))?;
            ok(&format!("added .state({value}) to src/lib.rs"));
        }
        Some(_) => {}
        None => println!("  register it: add `.state({value})` to your `App::new()`"),
    }
    Ok(())
}

fn repository_source(n: &Names, import: &str) -> String {
    format!(
        r#"{import}
use chyabrung::prelude::*;

#[derive(Debug, Clone, Default)]
pub struct {ty}Repository;

impl {ty}Repository {{
    pub fn new() -> Self {{
        Self
    }}

    pub async fn page(&self, page: u64) -> Result<Page<{ty}>> {{
        {ty}::query().latest().paginate(page, 20).await
    }}

    pub async fn find(&self, id: i64) -> Result<{ty}> {{
        {ty}::find(id).await
    }}

    pub async fn create(&self, data: &impl Serialize) -> Result<{ty}> {{
        {ty}::create(data).await
    }}

    pub async fn update(&self, {var}: &mut {ty}, data: &impl Serialize) -> Result<()> {{
        {var}.edit(|{var}| {var}.fill(data)).await
    }}

    pub async fn delete(&self, {var}: {ty}) -> Result<()> {{
        {var}.delete().await?;
        Ok(())
    }}
}}
"#,
        ty = n.ty,
        var = n.var(),
    )
}

/// `chy make:repository Post`
pub fn repository(name: &str) -> CliResult {
    let base = snake(name);
    let n = Names::new(base.strip_suffix("_repository").unwrap_or(&base));
    if n.ty.is_empty() {
        return Err("give the model a name, e.g. `chy make:repository Post`".into());
    }
    check_name(name, &n.file)?;
    in_app()?;
    let Some((_, module)) = find_model(&n.file) else {
        return Err(format!("there is no model `{0}`; create it with `chy make:model {0} -m`", n.ty));
    };
    let (dir, file) = (Path::new("src/repositories"), format!("{}_repository", n.file));
    write_new(&dir.join(format!("{file}.rs")), &repository_source(&n, &format!("use {module}::{};", n.ty)))?;
    register_module(dir, &file, Some(&format!("{}Repository", n.ty)))?;
    declare_mod("repositories")?;
    register_state(&format!("repositories::{}Repository::new()", n.ty))?;
    println!();
    println!("  use it: take `State({}): State<{}Repository>` in a handler", rust_name(&n.table), n.ty);
    Ok(())
}

/// The service of a module. With a repository, it is the only one that uses it.
fn service_source(n: &Names, repository: bool) -> String {
    let (ty, var, many) = (&n.ty, n.var(), rust_name(&n.table));
    let (import, body, new) = if repository {
        (format!("{{{ty}, {ty}Repository, {ty}Request}}"), format!(" {{\n    {many}: {ty}Repository,\n}}"), format!("Self {{ {many}: {ty}Repository::new() }}"))
    } else {
        (format!("{{{ty}, {ty}Request}}"), ";".to_string(), "Self".to_string())
    };
    let (page, create, save, delete) = if repository {
        (
            format!("self.{many}.page(page).await"),
            format!("self.{many}.create(input).await"),
            format!("self.{many}.update(&mut {var}, &input).await?;\n        self.{many}.find({var}.id).await"),
            format!("self.{many}.delete({var}).await"),
        )
    } else {
        (
            format!("{ty}::query().latest().paginate(page, 20).await"),
            format!("{ty}::create(input).await"),
            format!("{var}.edit(|{var}| {var}.fill(&input)).await?;\n        {var}.refresh().await"),
            format!("{var}.delete().await?;\n        Ok(())"),
        )
    };
    let find = if repository {
        format!("    pub async fn find(&self, id: i64) -> Result<{ty}> {{\n        self.{many}.find(id).await\n    }}\n\n")
    } else {
        String::new()
    };
    format!(
        r#"use super::{import};
use chyabrung::prelude::*;

#[derive(Debug, Clone, Default)]
pub struct {ty}Service{body}

impl {ty}Service {{
    pub fn new() -> Self {{
        {new}
    }}

    pub async fn page(&self, page: u64) -> Result<Page<{ty}>> {{
        {page}
    }}

{find}    pub async fn create(&self, input: &{ty}Request) -> Result<{ty}> {{
        {create}
    }}

    pub async fn update(&self, mut {var}: {ty}, input: {ty}Request) -> Result<{ty}> {{
        {save}
    }}

    pub async fn delete(&self, {var}: {ty}) -> Result<()> {{
        {delete}
    }}
}}
"#
    )
}

fn controller_source(n: &Names, repository: bool) -> String {
    let (ty, var) = (&n.ty, n.var());
    let service = format!("State(service): State<{ty}Service>");
    // With a repository, records only come from there.
    let (record, find) = if repository { ("Path(id): Path<i64>".to_string(), "service.find(id).await?".to_string()) } else { (format!("{var}: {ty}"), var.to_string()) };
    let show = if repository { format!("{service}, {record}") } else { record.clone() };
    let import = if repository { format!("{{{ty}Request, {ty}Resource, {ty}Service}}") } else { format!("{{{ty}, {ty}Request, {ty}Resource, {ty}Service}}") };
    let update = if repository {
        format!("let {var} = {find};\n        Ok({ty}Resource::make(service.update({var}, input).await?))")
    } else {
        format!("Ok({ty}Resource::make(service.update({var}, input).await?))")
    };
    format!(
        r#"use super::{import};
use chyabrung::prelude::*;

#[derive(Deserialize)]
struct Paging {{
    page: Option<u64>,
}}

pub struct {ty}Controller;

#[controller]
impl {ty}Controller {{
    async fn index({service}, Query(paging): Query<Paging>) -> Result<ResourceCollection<{ty}Resource>> {{
        Ok({ty}Resource::collection(service.page(paging.page.unwrap_or(1)).await?))
    }}

    async fn store({service}, input: {ty}Request) -> Result<Resource<{ty}Resource>> {{
        Ok({ty}Resource::make(service.create(&input).await?).created())
    }}

    async fn show({show}) -> Result<Resource<{ty}Resource>> {{
        Ok({ty}Resource::make({find}))
    }}

    async fn update({service}, {record}, input: {ty}Request) -> Result<Resource<{ty}Resource>> {{
        {update}
    }}

    async fn destroy({service}, {record}) -> Result<NoContent> {{
        service.delete({find}).await?;
        Ok(NoContent)
    }}
}}
"#
    )
}

fn mod_source(n: &Names, repository: bool) -> String {
    let ty = &n.ty;
    let mut parts = vec![
        ("controller", format!("{ty}Controller")),
        ("model", ty.clone()),
        ("request", format!("{ty}Request")),
        ("response", format!("{ty}Resource")),
        ("service", format!("{ty}Service")),
    ];
    if repository {
        parts.insert(2, ("repository", format!("{ty}Repository")));
    }
    let mods: String = parts.iter().map(|(file, _)| format!("mod {file};\n")).collect();
    let uses: String = parts.iter().map(|(file, item)| format!("pub use {file}::{item};\n")).collect();
    format!(
        "use chyabrung::prelude::*;\n\n{mods}\n{uses}\npub fn routes(route: &mut Route) {{\n    route.resource(\"/{}\", {ty}Controller);\n}}\n",
        n.table
    )
}

/// The files of a module, without the folder.
fn sources(n: &Names, fields: &[FieldSpec], repository: bool) -> Vec<(&'static str, String)> {
    let columns: Vec<String> = fields.iter().map(|f| f.name.clone()).collect();
    let mut files = vec![
        ("mod.rs", mod_source(n, repository)),
        ("model.rs", crate::tenancy::model(resource::model_source(n, fields))),
        ("request.rs", resource::request_source(n, fields)),
        ("response.rs", resource::response_source(n, "super", &columns)),
        ("service.rs", service_source(n, repository)),
        ("controller.rs", controller_source(n, repository)),
    ];
    if repository {
        files.push(("repository.rs", repository_source(n, &format!("use super::{};", n.ty))));
    }
    files
}

/// `chy make:module Orders [--fields "title,total:int"] [--repository]`
pub fn run(name: &str, fields: Option<&str>, repository: bool) -> CliResult {
    if !Path::new("Cargo.toml").exists() {
        return Err("no Cargo.toml here: run `chy make:module` inside a Chyabrung app".into());
    }
    let fields = resource::parse_fields(fields)?;
    let n = Names::new(&snake(name).singular());
    if n.ty.is_empty() {
        return Err("give the module a name, e.g. `chy make:module Orders`".into());
    }
    check_name(name, &n.file)?;
    let krate = package_name()?.replace('-', "_");
    let dir = PathBuf::from(format!("src/modules/{}", n.table));
    let test = PathBuf::from(format!("tests/{}.rs", n.file));
    for path in [&dir, &test, &PathBuf::from(format!("src/models/{}.rs", n.file))] {
        if path.exists() {
            return Err(format!("{} already exists; nothing was created", path.display()));
        }
    }
    for (file, source) in sources(&n, &fields, repository) {
        write_new(&dir.join(file), &source)?;
    }
    let module = rust_name(&n.table);
    register_module(Path::new("src/modules"), &module, None)?;
    declare_mod("modules")?;
    register_state(&format!("modules::{module}::{}Service::new()", n.ty))?;

    let migration = format!("migrations/{}_create_{}_table.rs", crate::util::migration_timestamp(), n.table);
    write_new(Path::new(&migration), &crate::tenancy::migration(resource::migration_rs(&n, &fields)))?;
    resource::rebuild_migrations();

    let line = format!("crate::modules::{module}::routes(route);");
    let routes_file = Path::new("src/routes/api.rs");
    let routes = std::fs::read_to_string(routes_file).unwrap_or_default();
    let added = resource::add_to_routes(&routes, &line, "crate::modules::");
    if let Some(new) = &added {
        std::fs::write(routes_file, new).map_err(|e| format!("src/routes/api.rs: {e}"))?;
        ok(&format!("added {line} to src/routes/api.rs"));
    }
    write_new(&test, &crate::tenancy::test(resource::test_source(&n, &fields, &krate)))?;

    println!();
    if added.is_none() {
        println!("  add this line to `pub fn routes` in src/routes/api.rs:\n      {line}");
    }
    println!("  next: `chy db:migrate` to create the `{}` table, then `chy test`", n.table);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modules_are_rust() {
        let fields = resource::parse_fields(Some("title,type:int?")).unwrap();
        for repository in [false, true] {
            for (file, source) in sources(&Names::new("Order"), &fields, repository) {
                syn::parse_file(&source).unwrap_or_else(|e| panic!("{file}: {e}\n{source}"));
                assert!(!source.contains("//") && !source.contains("crate::"), "{file}:\n{source}");
            }
        }
        let named = controller_source(&Names::new("Service"), false);
        assert!(named.contains("State(service): State<ServiceService>, record: Service, input: ServiceRequest"), "{named}");
        let service = service_source(&Names::new("Order"), true);
        assert!(service.contains("orders: OrderRepository,") && !service.contains("Order::"), "{service}");
        assert!(!controller_source(&Names::new("Order"), true).contains("order: Order"));
    }

    #[test]
    fn registers_with_the_app() {
        let app = "pub fn app(db: Db) -> App {\n    App::new()\n        .state(db)\n        .middleware(logger())\n}\n";
        let new = add_state(app, "services::PaymentService::new()").unwrap();
        assert!(new.contains("        .state(db)\n        .state(services::PaymentService::new())\n        .middleware"), "{new}");
        assert_eq!(add_state(&new, "services::PaymentService::new()").unwrap(), new);
        let bare = add_state("pub fn app() -> App {\n    App::new()\n        .routes(routes)\n}\n", "x()").unwrap();
        assert!(bare.contains("App::new()\n        .state(x())\n        .routes"), "{bare}");
        assert!(add_state("fn main() {}", "x()").is_none());
    }
}
