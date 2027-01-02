//! `chy make:resource Comment`: model + migration + request + controller +
//! route + test, all in one command (like `nest g resource`).

use crate::make::declare_mod;
use crate::util::{check_name, ok, package_name, pascal, read_or_empty, rust_name, snake, table_of, write_new, CliResult};
use std::path::{Path, PathBuf};

/// One column, from `--fields "title:string,body:text,views:int,bio:text?"`.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldSpec {
    pub name: String,
    pub kind: Kind,
    pub optional: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    String,
    Text,
    Int,
    Float,
    Decimal,
    Bool,
    Date,
    BsDate,
    Timestamp,
    Uuid,
    Json,
}

impl Kind {
    fn rust(self) -> &'static str {
        match self {
            Kind::String | Kind::Text | Kind::Decimal => "String",
            Kind::Int => "i64",
            Kind::Float => "f64",
            Kind::Bool => "bool",
            Kind::Date => "Date",
            Kind::BsDate => "BsDate",
            Kind::Timestamp => "Timestamp",
            Kind::Uuid => "Uuid",
            Kind::Json => "JsonValue",
        }
    }
    /// A sample JSON value for the generated test (`n` varies it).
    fn sample(self, field: &str, n: u32) -> String {
        match self {
            Kind::String | Kind::Text => format!("\"{} {n}\"", field.replace('_', " ")),
            Kind::Int => format!("{n}"),
            Kind::Float => format!("{n}.5"),
            // No zero at the end: SQLite would leave it out.
            Kind::Decimal => format!("\"{n}.25\""),
            Kind::Bool => (n % 2 == 1).to_string(),
            Kind::Date => format!("\"2026-01-{n:02}\""),
            Kind::BsDate => format!("\"2083-01-{n:02}\""),
            Kind::Timestamp => format!("\"2026-01-{n:02}T10:00:00Z\""),
            Kind::Uuid => format!("\"00000000-0000-4000-8000-{n:012}\""),
            Kind::Json => format!("{{\"number\": {n}}}"),
        }
    }
}

/// Parse `--fields`. Default: one `name:string` column.
pub fn parse_fields(spec: Option<&str>) -> CliResult<Vec<FieldSpec>> {
    let Some(spec) = spec.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(vec![FieldSpec { name: "name".into(), kind: Kind::String, optional: false }]);
    };
    let mut out: Vec<FieldSpec> = Vec::new();
    for part in spec.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let (name, ty) = part.split_once(':').unwrap_or((part, "string"));
        let name = snake(name.trim());
        let ty = ty.trim().to_ascii_lowercase();
        let (ty, optional) = match ty.strip_suffix('?') {
            Some(t) => (t.to_string(), true),
            None => (ty, false),
        };
        let kind = match ty.as_str() {
            "string" | "str" | "varchar" => Kind::String,
            "text" => Kind::Text,
            "int" | "integer" | "i64" | "bigint" => Kind::Int,
            "float" | "double" | "f64" | "number" => Kind::Float,
            "decimal" | "numeric" => Kind::Decimal,
            "bool" | "boolean" => Kind::Bool,
            "date" => Kind::Date,
            "bs_date" | "bsdate" => Kind::BsDate,
            "timestamp" | "datetime" => Kind::Timestamp,
            "uuid" => Kind::Uuid,
            "json" | "jsonb" => Kind::Json,
            other => {
                return Err(format!("unknown field type `{other}` for `{name}`; use string, text, int, float, decimal, bool, date, bs_date, timestamp, uuid or json (add `?` for optional)"))
            }
        };
        if !name.starts_with(|c: char| c.is_ascii_alphabetic()) || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(format!("`{part}`: a field name starts with a letter, and has only letters, digits and `_`"));
        }
        if crate::util::is_keyword(&name) && rust_name(&name) == name {
            return Err(format!("`{name}` cannot be the name of a field in Rust; choose another one"));
        }
        if ["id", "created_at", "updated_at"].contains(&name.as_str()) {
            return Err(format!("`{name}` is added automatically; leave it out of --fields"));
        }
        if out.iter().any(|f| f.name == name) {
            return Err(format!("field `{name}` is listed twice"));
        }
        out.push(FieldSpec { name, kind, optional });
    }
    if out.is_empty() {
        return Err("--fields is empty".into());
    }
    Ok(out)
}

/// Names derived from the resource name.
pub struct Names {
    /// `Comment`
    pub ty: String,
    /// `comment`
    pub file: String,
    /// `comments`
    pub table: String,
}

impl Names {
    pub fn new(name: &str) -> Self {
        let base = snake(name);
        let base = base.trim_end_matches("_controller").to_string();
        let ty = pascal(&base);
        // The table `#[model]` looks for.
        Self { table: table_of(&ty), ty, file: base }
    }

    /// The variable that holds a record. The generated handlers have an
    /// `input` and a `service` of their own.
    pub fn var(&self) -> &str {
        match self.file.as_str() {
            "input" | "service" => "record",
            file => file,
        }
    }
}

pub fn model_source(n: &Names, fields: &[FieldSpec]) -> String {
    let cols: String = fields.iter().map(|f| format!("    pub {}: {},\n", rust_name(&f.name), rust_ty(f))).collect();
    format!(
        r#"use chyabrung::prelude::*;
{imports}
#[model]
pub struct {ty} {{
    pub id: i64,
{cols}    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}}
"#,
        ty = n.ty,
        imports = imports(fields),
    )
}

/// What the fields need besides the prelude.
fn imports(fields: &[FieldSpec]) -> &'static str {
    if fields.iter().any(|f| f.kind == Kind::Uuid) {
        "use chyabrung::str::Uuid;\n"
    } else {
        ""
    }
}

/// The migration that creates the resource's table.
pub fn migration_rs(n: &Names, fields: &[FieldSpec]) -> String {
    let cols: String = fields
        .iter()
        .map(|f| {
            let mut c = match f.kind {
                Kind::String | Kind::BsDate => format!("table.string(\"{}\")", f.name),
                Kind::Text => format!("table.text(\"{}\")", f.name),
                Kind::Int => format!("table.big_integer(\"{}\")", f.name),
                Kind::Float => format!("table.float(\"{}\")", f.name),
                Kind::Decimal => format!("table.decimal(\"{}\", 15, 2)", f.name),
                Kind::Bool => format!("table.boolean(\"{}\")", f.name),
                Kind::Date => format!("table.date(\"{}\")", f.name),
                Kind::Timestamp => format!("table.timestamp(\"{}\")", f.name),
                Kind::Uuid => format!("table.uuid(\"{}\")", f.name),
                Kind::Json => format!("table.json(\"{}\")", f.name),
            };
            if f.optional {
                c.push_str(".nullable()");
            } else if f.kind == Kind::Bool {
                c.push_str(".default(false)");
            }
            if matches!(f.kind, Kind::Int | Kind::Uuid) && f.name.ends_with("_id") {
                c.push_str(".index()");
            }
            format!("        {c};\n")
        })
        .collect();
    format!(
        r#"use chyabrung::db::Schema;

pub fn up(schema: &mut Schema) {{
    schema.create("{table}", |table| {{
        table.id();
{cols}        table.timestamps();
    }});
}}

pub fn down(schema: &mut Schema) {{
    schema.drop_if_exists("{table}");
}}
"#,
        table = n.table
    )
}

/// `migrations!()` reads the folder when the crate compiles: mark the crate
/// root as changed so a newly added migration is included in the next build.
pub fn rebuild_migrations() {
    for f in ["src/lib.rs", "src/main.rs"] {
        if let Ok(s) = std::fs::read(f) {
            let _ = std::fs::write(f, s);
            return;
        }
    }
}

pub fn request_source(n: &Names, fields: &[FieldSpec]) -> String {
    let mut body = String::new();
    for f in fields {
        let rule = match (f.kind, f.optional) {
            (Kind::String, false) => Some("#[validate(required, max = 255)]"),
            (Kind::String, true) => Some("#[validate(max = 255)]"),
            (Kind::Text, false) => Some("#[validate(required)]"),
            // 13 characters always fit in `DECIMAL(15, 2)`.
            (Kind::Decimal, false) => Some("#[validate(required, max_decimals = 2, max = 13)]"),
            (Kind::Decimal, true) => Some("#[validate(max_decimals = 2, max = 13)]"),
            (Kind::Bool, false) => Some("#[serde(default)]"),
            _ => None,
        };
        if let Some(r) = rule {
            body.push_str(&format!("    {r}\n"));
        }
        body.push_str(&format!("    pub {}: {},\n", rust_name(&f.name), rust_ty(f)));
    }
    format!(
        r#"use chyabrung::prelude::*;
{imports}
#[derive(Debug, Deserialize, Serialize, Validate)]
pub struct {ty}Request {{
{body}}}
"#,
        ty = n.ty,
        imports = imports(fields),
    )
}

/// `chy make:request Post [--fields "title,body:text"]`: a validated input type in `src/requests/`.
pub fn request(name: &str, fields: Option<&str>) -> CliResult {
    if !Path::new("Cargo.toml").exists() {
        return Err("no Cargo.toml here: run `chy make:request` inside a Chyabrung app".into());
    }
    let fields = parse_fields(fields)?;
    let base = snake(name);
    let n = Names::new(base.trim_end_matches("_request"));
    if n.ty.is_empty() {
        return Err("give the request a name, e.g. `chy make:request Post`".into());
    }
    check_name(name, &n.file)?;
    let path = PathBuf::from(format!("src/requests/{}.rs", n.file));
    if path.exists() {
        return Err(format!("{} already exists; nothing was created", path.display()));
    }
    write_new(&path, &request_source(&n, &fields))?;
    register_module(Path::new("src/requests"), &n.file, Some(&format!("{}Request", n.ty)))?;
    declare_mod("requests")?;
    println!();
    println!("  next: add rules to the fields in {}, then take it in a handler:", path.display());
    println!("      async fn store(input: {}Request) -> Result<Created<{}>> {{ ... }}", n.ty, n.ty);
    Ok(())
}

/// The API resource for a model: how it looks as JSON. `columns` are the
/// model's fields between `id` and the timestamps.
pub fn response_source(n: &Names, module: &str, columns: &[String]) -> String {
    let mut keys = vec!["id".to_string()];
    keys.extend(columns.iter().filter(|c| !matches!(c.as_str(), "id" | "created_at" | "updated_at")).cloned());
    keys.extend(["created_at".to_string(), "updated_at".to_string()]);
    let width = keys.iter().map(|k| k.len()).max().unwrap_or(0);
    let lines: String = keys
        .iter()
        .map(|k| format!("            \"{k}\": {pad}self.{field},\n", field = rust_name(k), pad = " ".repeat(width - k.len())))
        .collect();
    format!(
        r#"use {module}::{ty};
use chyabrung::prelude::*;

#[resource({ty})]
pub struct {ty}Resource;

impl JsonResource for {ty}Resource {{
    fn to_array(&self) -> JsonValue {{
        json!({{
{lines}        }})
    }}
}}
"#,
        ty = n.ty,
    )
}

/// The `pub` fields of the model in `src/models/<file>.rs`, leaving out
/// relations, `#[not_column]` fields and fields serde never sends.
pub fn model_columns(source: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut skip = false;
    let mut in_struct = false;
    for line in source.lines() {
        let t = line.trim();
        if t.starts_with("pub struct ") && t.ends_with('{') {
            in_struct = true;
            continue;
        }
        if !in_struct {
            continue;
        }
        if t == "}" {
            break;
        }
        if t.starts_with("#[") {
            let relation = ["has_many", "has_one", "belongs_to", "belongs_to_many", "morph_many", "morph_one", "not_column"]
                .iter()
                .any(|k| t.strip_prefix("#[").is_some_and(|r| r.starts_with(k) && r[k.len()..].starts_with([']', '('])));
            let relation = relation || t.starts_with("#[morph_to(");
            if relation || (t.starts_with("#[serde(") && t.contains("skip")) {
                skip = true;
            }
            continue;
        }
        if let Some(rest) = t.strip_prefix("pub ") {
            if let Some((name, _)) = rest.split_once(':') {
                if !skip {
                    out.push(name.trim().trim_start_matches("r#").to_string());
                }
            }
            skip = false;
        }
    }
    out
}

/// Write `src/responses/<file>_resource.rs` and list it in `src/responses/mod.rs`.
fn write_response(n: &Names, module: &str, columns: &[String]) -> CliResult {
    write_new(&PathBuf::from(format!("src/responses/{}_resource.rs", n.file)), &response_source(n, module, columns))?;
    register_module(Path::new("src/responses"), &format!("{}_resource", n.file), Some(&format!("{}Resource", n.ty)))?;
    declare_mod("responses")
}

/// `chy make:response Post`: how the `Post` model looks as JSON, in `src/responses/`.
pub fn response(name: &str) -> CliResult {
    if !Path::new("Cargo.toml").exists() {
        return Err("no Cargo.toml here: run `chy make:response` inside a Chyabrung app".into());
    }
    let base = snake(name);
    let base = base.trim_end_matches("_resource").trim_end_matches("_response");
    let n = Names::new(base);
    if n.ty.is_empty() {
        return Err("give the model a name, e.g. `chy make:response Post`".into());
    }
    check_name(name, &n.file)?;
    let path = PathBuf::from(format!("src/responses/{}_resource.rs", n.file));
    if path.exists() {
        return Err(format!("{} already exists; nothing was created", path.display()));
    }
    let Some((model, module)) = crate::module::find_model(&n.file) else {
        return Err(format!("there is no model `{0}`; create it with `chy make:model {0} -m`", n.ty));
    };
    let source = std::fs::read_to_string(&model).map_err(|e| format!("cannot read {}: {e}", model.display()))?;
    write_response(&n, &module, &model_columns(&source))?;
    println!();
    println!("  next: return it from a controller:");
    println!("      async fn show({}: {}) -> Resource<{}Resource> {{ {}Resource::make({}) }}", n.var(), n.ty, n.ty, n.ty, n.var());
    Ok(())
}

pub fn controller_source(n: &Names) -> String {
    let var = n.var();
    format!(
        r#"use crate::models::{ty};
use crate::requests::{ty}Request;
use crate::responses::{ty}Resource;
use chyabrung::prelude::*;

#[derive(Deserialize)]
struct Paging {{
    page: Option<u64>,
}}

pub struct {ty}Controller;

#[controller]
impl {ty}Controller {{
    async fn index(Query(paging): Query<Paging>) -> Result<ResourceCollection<{ty}Resource>> {{
        Ok({ty}Resource::collection({ty}::query().latest().paginate(paging.page.unwrap_or(1), 20).await?))
    }}

    async fn store(input: {ty}Request) -> Result<Resource<{ty}Resource>> {{
        Ok({ty}Resource::make({ty}::create(&input).await?).created())
    }}

    async fn show({var}: {ty}) -> Resource<{ty}Resource> {{
        {ty}Resource::make({var})
    }}

    async fn update(mut {var}: {ty}, input: {ty}Request) -> Result<Resource<{ty}Resource>> {{
        {var}.edit(|{var}| {var}.fill(&input)).await?;
        Ok({ty}Resource::make({var}.refresh().await?))
    }}

    async fn destroy({var}: {ty}) -> Result<NoContent> {{
        {var}.delete().await?;
        Ok(NoContent)
    }}
}}
"#,
        ty = n.ty,
    )
}

pub fn test_source(n: &Names, fields: &[FieldSpec], krate: &str) -> String {
    let obj = |k: u32| -> String {
        let pairs: Vec<String> = fields.iter().map(|f| format!("\"{}\": {}", f.name, f.kind.sample(&f.name, k))).collect();
        format!("json!({{{}}})", pairs.join(", "))
    };
    let first = &fields[0];
    let (created, updated) = (obj(1), obj(2));
    let check = |k: u32| match (first.kind, first.kind.sample(&first.name, k)) {
        (Kind::Json, sample) => format!("assert_json_path(\"data.{}\", json!({sample}))", first.name),
        (_, sample) => format!("assert_json_path(\"data.{}\", {sample})", first.name),
    };
    let (check_created, check_updated) = (check(1), check(2));
    // A complete body with one required text left empty: parsed fine, then rejected by the rules.
    let invalid = fields
        .iter()
        .find(|f| !f.optional && matches!(f.kind, Kind::String | Kind::Text | Kind::Decimal))
        .map(|bad| {
            let pairs: Vec<String> = fields
                .iter()
                .map(|f| {
                    let v = if f.name == bad.name { "\"\"".to_string() } else { f.kind.sample(&f.name, 1) };
                    format!("\"{}\": {v}", f.name)
                })
                .collect();
            format!(
                "
    c.post(\"/api/{t}\").csrf().json(&json!({{{}}})).send().await.assert_invalid(\"{}\");",
                pairs.join(", "),
                bad.name,
                t = n.table
            )
        })
        .unwrap_or_default();
    format!(
        r#"use chyabrung::prelude::*;
use chyabrung_testing::{{test_db_with, TestClient}};

async fn client() -> TestClient {{
    let db = test_db_with(&{krate}::migrator().expect("read migrations")).await;
    TestClient::new({krate}::app(db, Key::generate()))
}}

#[chyabrung::test]
async fn {file}_crud() {{
    let c = client().await;
    c.get("/api/{table}").send().await.assert_ok();
    c.get("/api/{table}?page=2").send().await.assert_ok().assert_json_path("meta.current_page", 2);
{invalid}
    let item: serde_json::Value = c.post("/api/{table}").csrf().json(&{created}).send().await.assert_status(201).json();
    let id = item["data"]["id"].as_i64().unwrap();

    c.get("/api/{table}").send().await.assert_ok().assert_json_path("meta.total", 1);
    c.get(&format!("/api/{table}/{{id}}")).send().await.assert_ok().{check_created};
    c.put(&format!("/api/{table}/{{id}}")).csrf().json(&{updated}).send().await.assert_ok().{check_updated};
    c.delete(&format!("/api/{table}/{{id}}")).csrf().send().await.assert_status(204);
    c.get(&format!("/api/{table}/{{id}}")).send().await.assert_not_found();
}}
"#,
        table = n.table,
        file = n.file,
    )
}

fn rust_ty(f: &FieldSpec) -> String {
    if f.optional {
        format!("Option<{}>", f.kind.rust())
    } else {
        f.kind.rust().to_string()
    }
}

/// Add `pub mod x;` and (optionally) `pub use x::Item;` to a folder's `mod.rs`.
pub fn register_module(dir: &Path, module: &str, reexport: Option<&str>) -> CliResult {
    let mod_rs = dir.join("mod.rs");
    let mut content = read_or_empty(&mod_rs)?;
    let mod_line = format!("pub mod {module};");
    if !content.lines().any(|l| l.trim() == mod_line) {
        content = insert_after_last(&content, "pub mod ", &mod_line);
    }
    if let Some(item) = reexport {
        let use_line = format!("pub use {module}::{item};");
        if !content.lines().any(|l| l.trim() == use_line) {
            content = insert_after_last(&content, "pub use ", &use_line);
        }
    }
    std::fs::write(&mod_rs, content).map_err(|e| format!("cannot write {}: {e}", mod_rs.display()))
}

/// Insert `line` after the last whole line starting with `prefix` (or at the end).
fn insert_after_last(content: &str, prefix: &str, line: &str) -> String {
    let mut lines: Vec<String> = content.lines().map(str::to_owned).collect();
    match lines.iter().rposition(|l| l.starts_with(prefix) && l.contains(';')) {
        Some(i) => lines.insert(i + 1, line.to_string()),
        None => {
            if lines.last().is_some_and(|l| !l.trim().is_empty()) {
                lines.push(String::new());
            }
            lines.push(line.to_string());
        }
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

/// Add `route.resource("/comments", CommentController);` to `pub fn routes` in
/// `src/routes/api.rs`: after its last `route.resource(...)` line, or at the
/// end of the function. Returns `None` (and changes nothing) when there is no
/// `pub fn routes`.
pub fn add_route(routes: &str, n: &Names) -> Option<String> {
    let line = format!("route.resource(\"/{}\", {}Controller);", n.table, n.ty);
    if routes.lines().any(|l| !l.trim_start().starts_with("//") && l.contains(&line)) {
        return Some(routes.to_string());
    }
    let mut lines: Vec<String> = add_to_routes(routes, &line, "route.resource(")?.lines().map(str::to_owned).collect();
    if !lines.iter().any(|l| l.trim() == "use crate::controllers::*;") {
        let import = format!("use crate::controllers::{}Controller;", n.ty);
        if !lines.iter().any(|l| l.trim() == import) {
            let at = lines.iter().rposition(|l| l.starts_with("use ")).map(|i| i + 1).unwrap_or(0);
            lines.insert(at, import);
        }
    }
    let mut out = lines.join("\n");
    out.push('\n');
    Some(out)
}

/// Whether the routes come from `controllers!()`, so that a controller names its own address.
pub fn finds_controllers(routes: &str) -> bool {
    routes.lines().any(|l| !l.trim_start().starts_with("//") && l.contains("controllers!("))
}

/// Give a controller its address: `#[controller(resource = "/comments")]`.
pub fn with_address(source: &str, table: &str) -> String {
    source.replacen("#[controller]", &format!("#[controller(resource = \"/{table}\")]"), 1)
}

/// Add `line` to `pub fn routes`: after its last line that starts with
/// `like`, or at the end of the function.
pub fn add_to_routes(routes: &str, line: &str, like: &str) -> Option<String> {
    let mut lines: Vec<String> = routes.lines().map(str::to_owned).collect();
    let start = lines.iter().position(|l| l.trim_start().starts_with("pub fn routes("))?;
    let end = start + lines[start..].iter().position(|l| l.trim_end() == "}")?;
    let at = match lines[start..end].iter().rposition(|l| l.trim_start().starts_with(like)) {
        Some(i) => start + i + 1,
        None => end,
    };
    lines.insert(at, format!("    {line}"));
    Some(lines.join("\n") + "\n")
}

/// `chy make:resource Comment [--fields "body:text,post_id:int"]`
pub fn run(name: &str, fields: Option<&str>) -> CliResult {
    if !Path::new("Cargo.toml").exists() {
        return Err("no Cargo.toml here: run `chy make:resource` inside a Chyabrung app".into());
    }
    let fields = parse_fields(fields)?;
    let n = Names::new(name);
    if n.ty.is_empty() {
        return Err("give the resource a name, e.g. `chy make:resource Comment`".into());
    }
    check_name(name, &n.file)?;
    let krate = package_name()?.replace('-', "_");
    let controller_file = PathBuf::from(format!("src/controllers/{}_controller.rs", n.file));
    for p in [
        PathBuf::from(format!("src/models/{}.rs", n.file)),
        PathBuf::from(format!("src/requests/{}.rs", n.file)),
        PathBuf::from(format!("src/responses/{}_resource.rs", n.file)),
        controller_file.clone(),
        PathBuf::from(format!("tests/{}.rs", n.file)),
    ] {
        if p.exists() {
            return Err(format!("{} already exists; nothing was created", p.display()));
        }
    }

    // model + migration
    write_new(&PathBuf::from(format!("src/models/{}.rs", n.file)), &crate::tenancy::model(model_source(&n, &fields)))?;
    register_module(Path::new("src/models"), &n.file, Some(&n.ty))?;
    declare_mod("models")?;
    let ts = crate::util::migration_timestamp();
    let base = format!("{ts}_create_{}_table", n.table);
    write_new(&PathBuf::from(format!("migrations/{base}.rs")), &crate::tenancy::migration(migration_rs(&n, &fields)))?;
    rebuild_migrations();

    // request + controller
    write_new(&PathBuf::from(format!("src/requests/{}.rs", n.file)), &request_source(&n, &fields))?;
    register_module(Path::new("src/requests"), &n.file, Some(&format!("{}Request", n.ty)))?;
    declare_mod("requests")?;
    write_response(&n, "crate::models", &fields.iter().map(|f| f.name.clone()).collect::<Vec<_>>())?;
    let routes_path = Path::new("src/routes/api.rs");
    let routes = std::fs::read_to_string(routes_path).unwrap_or_default();
    let found = finds_controllers(&routes);
    let controller = controller_source(&n);
    write_new(&controller_file, &if found { with_address(&controller, &n.table) } else { controller })?;
    register_module(Path::new("src/controllers"), &format!("{}_controller", n.file), Some(&format!("{}Controller", n.ty)))?;
    declare_mod("controllers")?;

    // route
    let mounted = match add_route(&routes, &n) {
        _ if found => true,
        Some(updated) => {
            if updated != routes {
                std::fs::write(routes_path, updated).map_err(|e| e.to_string())?;
                ok(&format!("added route.resource(\"/{}\", {}Controller) to src/routes/api.rs", n.table, n.ty));
            }
            true
        }
        None => false,
    };

    // test
    write_new(&PathBuf::from(format!("tests/{}.rs", n.file)), &crate::tenancy::test(test_source(&n, &fields, &krate)))?;

    println!();
    if !mounted {
        println!(
            "  add this line to `pub fn routes` in src/routes/api.rs:\n      route.resource(\"/{}\", {}Controller);",
            n.table, n.ty
        );
    }
    println!("  next: `chy db:migrate` to create the `{}` table, then `chy test`", n.table);
    println!("  docs: GET /api/{0}, POST /api/{0}, GET|PUT|PATCH|DELETE /api/{0}/{{id}} (see /docs)", n.table);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controllers_name_their_address() {
        assert!(finds_controllers("    route.controllers(controllers!());\n"));
        assert!(!finds_controllers("    // route.controllers(controllers!());\n    route.resource(\"/a\", A);\n"));
        let source = with_address(&controller_source(&Names::new("Comment")), "comments");
        assert!(source.contains("#[controller(resource = \"/comments\")]\nimpl CommentController"), "{source}");
    }

    #[test]
    fn names_fit_the_generated_code() {
        for name in ["Input", "Service"] {
            let source = controller_source(&Names::new(name));
            assert!(source.contains(&format!("async fn update(mut record: {name}, input: {name}Request)")), "{source}");
        }
        let n = Names::new("post_2");
        assert_eq!((n.ty.as_str(), n.file.as_str(), n.table.as_str()), ("Post2", "post_2", "post2s"), "the table of `struct Post2`");
        assert_eq!(insert_after_last("pub mod a;\npub mod b {\n}\n", "pub mod ", "pub mod c;"), "pub mod a;\npub mod c;\npub mod b {\n}\n");
    }

    #[test]
    fn parses_fields() {
        let f = parse_fields(Some("title:string, body:text, views:int, bio:text?, published:bool")).unwrap();
        assert_eq!(f.len(), 5);
        assert_eq!(f[2], FieldSpec { name: "views".into(), kind: Kind::Int, optional: false });
        assert!(f[3].optional);
        assert_eq!(parse_fields(None).unwrap()[0].name, "name");
        assert!(parse_fields(Some("x:blob")).is_err());
        let due = parse_fields(Some("due_on:bs_date?")).unwrap();
        assert!(model_source(&Names::new("Bill"), &due).contains("pub due_on: Option<BsDate>,"));
        assert!(migration_rs(&Names::new("Bill"), &due).contains("table.string(\"due_on\").nullable();"));
        assert!(parse_fields(Some("id:int")).is_err());
        assert!(parse_fields(Some("a,a")).is_err());
        assert!(parse_fields(Some("prix\u{20ac}")).is_err());
        assert!(parse_fields(Some("self")).is_err());
    }

    #[test]
    fn every_type_has_its_field_column_and_rule() {
        let n = Names::new("Item");
        for (ty, rust, column, rule) in [
            ("string", "String", "string(\"x\")", "#[validate(required, max = 255)]"),
            ("text", "String", "text(\"x\")", "#[validate(required)]"),
            ("int", "i64", "big_integer(\"x\")", ""),
            ("float", "f64", "float(\"x\")", ""),
            ("decimal", "String", "decimal(\"x\", 15, 2)", "#[validate(required, max_decimals = 2, max = 13)]"),
            ("bool", "bool", "boolean(\"x\").default(false)", "#[serde(default)]"),
            ("date", "Date", "date(\"x\")", ""),
            ("bs_date", "BsDate", "string(\"x\")", ""),
            ("timestamp", "Timestamp", "timestamp(\"x\")", ""),
            ("uuid", "Uuid", "uuid(\"x\")", ""),
            ("json", "JsonValue", "json(\"x\")", ""),
        ] {
            let of = |spec: &str| parse_fields(Some(spec)).unwrap();
            let (must, may) = (of(&format!("x:{ty}")), of(&format!("x:{ty}?")));
            assert!(model_source(&n, &must).contains(&format!("pub x: {rust},")), "{ty}");
            assert!(model_source(&n, &may).contains(&format!("pub x: Option<{rust}>,")), "{ty}");
            assert!(migration_rs(&n, &must).contains(&format!("table.{column};")), "{ty}");
            assert!(migration_rs(&n, &may).contains(".nullable();"), "{ty}");
            let request = request_source(&n, &must);
            assert!(request.contains(rule) && (rule.is_empty() != request.contains("    #[")), "{ty}: {request}");
            for source in [model_source(&n, &must), request, test_source(&n, &must, "app")] {
                assert_eq!(source.contains("chyabrung::str::Uuid"), ty == "uuid" && !source.contains("chyabrung_testing"), "{ty}");
                syn::parse_file(&source).unwrap_or_else(|e| panic!("{ty}: {e}\n{source}"));
            }
        }
    }

    #[test]
    fn fields_may_be_rust_keywords() {
        let n = Names::new("Room");
        let fields = parse_fields(Some("type,name")).unwrap();
        let model = model_source(&n, &fields);
        assert!(model.contains("pub r#type: String,"));
        assert!(request_source(&n, &fields).contains("pub r#type: String,"));
        assert!(migration_rs(&n, &fields).contains("table.string(\"type\")"));
        assert!(controller_source(&n).contains("room.edit(|room| room.fill(&input)).await?;"));
        let response = response_source(&n, "crate::models", &model_columns(&model));
        assert!(response.contains("\"type\":       self.r#type,"), "{response}");
        for source in [model, response, request_source(&n, &fields), controller_source(&n)] {
            syn::parse_file(&source).unwrap();
        }
    }

    #[test]
    fn generates_sources() {
        let n = Names::new("BlogPost");
        assert_eq!((n.ty.as_str(), n.file.as_str(), n.table.as_str()), ("BlogPost", "blog_post", "blog_posts"));
        let f = parse_fields(Some("title,body:text?,draft:bool")).unwrap();
        assert!(model_source(&n, &f).contains("pub body: Option<String>,"));
        let rs = migration_rs(&n, &parse_fields(Some("title,body:text?,draft:bool,user_id:int")).unwrap());
        assert!(rs.contains("schema.create(\"blog_posts\", |table| {"));
        assert!(rs.contains("table.string(\"title\");"));
        assert!(rs.contains("table.text(\"body\").nullable();"));
        assert!(rs.contains("table.boolean(\"draft\").default(false);"));
        assert!(rs.contains("table.big_integer(\"user_id\").index();"));
        assert!(rs.contains("schema.drop_if_exists(\"blog_posts\")"));
        assert!(request_source(&n, &f).contains("#[validate(required, max = 255)]\n    pub title: String,"));
        let c = controller_source(&n);
        assert!(c.contains("paginate(paging.page.unwrap_or(1), 20)"), "{c}");
        assert!(c.contains("#[controller]\nimpl BlogPostController"));
        assert!(!c.contains("#[get"), "no route attributes");
        assert!(c.contains("blog_post.edit(|blog_post| blog_post.fill(&input)).await?;"));
        assert!(c.contains("async fn show(blog_post: BlogPost) -> Resource<BlogPostResource>"));
        assert!(!c.contains("Valid"), "no old extractor wrappers");
        assert!(test_source(&n, &f, "app").contains("assert_invalid(\"title\")"));
    }

    #[test]
    fn writes_responses_from_model_fields() {
        let model = "use chyabrung::prelude::*;\n\n#[model]\npub struct Post {\n    pub id: i64,\n    pub title: String,\n    #[serde(skip_serializing, default)]\n    pub secret: String,\n    #[belongs_to]\n    pub author: Option<User>,\n    #[has_many(foreign_key = \"post_id\")]\n    pub comments: Vec<Comment>,\n    #[not_column]\n    pub score: Option<i64>,\n    pub created_at: Option<String>,\n}\n";
        assert_eq!(model_columns(model), vec!["id", "title", "created_at"]);
        let src = response_source(&Names::new("BlogPost"), "crate::models", &["title".into(), "draft".into()]);
        assert!(src.contains("#[resource(BlogPost)]\npub struct BlogPostResource;"));
        assert!(src.contains("\"title\":      self.title,"), "{src}");
        assert!(src.contains("\"updated_at\": self.updated_at,"));
        let c = controller_source(&Names::new("BlogPost"));
        assert!(c.contains("BlogPostResource::collection("));
        assert!(c.contains("BlogPostResource::make(BlogPost::create(&input).await?).created()"));
    }

    #[test]
    fn adds_resource_to_routes() {
        let n = Names::new("Comment");
        let routes = "use crate::controllers::*;
use chyabrung::prelude::*;

pub fn routes(route: &mut Route) {
    route.get(\"/me\", me);

    route.resource(\"/posts\", PostController);

    route.get(\"/stats\", stats);
}
";
        let out = add_route(routes, &n).unwrap();
        assert!(out.contains("    route.resource(\"/posts\", PostController);
    route.resource(\"/comments\", CommentController);
"), "{out}");
        assert!(!out.contains("use crate::controllers::CommentController;"), "the glob import covers it");
        assert_eq!(add_route(&out, &n).unwrap(), out, "running twice changes nothing");
        let old = routes.replace("route.get(\"/stats\"", "// route.resource(\"/comments\", CommentController);\n    route.get(\"/stats\"");
        assert!(add_route(&old, &n).unwrap().contains("\n    route.resource(\"/comments\", CommentController);\n"), "a comment is not a route");
        assert!(add_route("fn r() {}", &n).is_none());
        let out = add_route("use chyabrung::prelude::*;

pub fn routes(route: &mut Route) {
}
", &n).unwrap();
        assert!(out.contains("use crate::controllers::CommentController;
"));
        assert!(out.contains("    route.resource(\"/comments\", CommentController);
}"), "{out}");
    }

}
