//! `chy make:*` generators.

use crate::util::{has_feature, in_app, pascal, read_or_empty, snake, table_of, write_new, CliResult};
use std::path::{Path, PathBuf};

fn add_mod(dir: &Path, module: &str) -> CliResult {
    let mod_rs = dir.join("mod.rs");
    let mut content = read_or_empty(&mod_rs)?;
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
    let mut content = read_or_empty(&mod_rs)?;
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

/// `chy make:model Comment [--fields "body:text,post_id:int"] [--migration]`:
/// the model, and with `--migration` the migration that creates its table.
pub fn model(name: &str, fields: Option<&str>, with_migration: bool) -> CliResult {
    let n = crate::resource::Names::new(name);
    if n.ty.is_empty() {
        return Err("give the model a name, e.g. `chy make:model Comment`".into());
    }
    crate::util::check_name(name, &n.file)?;
    in_app()?;
    let fields = match fields {
        Some(spec) => crate::resource::parse_fields(Some(spec))?,
        None => Vec::new(),
    };
    write_new(&PathBuf::from(format!("src/models/{}.rs", n.file)), &crate::tenancy::model(crate::resource::model_source(&n, &fields)))?;
    crate::resource::register_module(Path::new("src/models"), &n.file, Some(&n.ty))?;
    declare_mod("models")?;
    if with_migration {
        let ts = crate::util::migration_timestamp();
        let base = format!("{ts}_create_{}_table", n.table);
        write_new(&PathBuf::from(format!("migrations/{base}.rs")), &crate::tenancy::migration(crate::resource::migration_rs(&n, &fields)))?;
        crate::resource::rebuild_migrations();
    } else if !fields.is_empty() {
        println!("  add `--migration` to also create the `{}` table", n.table);
    }
    Ok(())
}

/// The shared email layout written to `templates/mail/layout.html`.
pub const MAIL_LAYOUT: &str = include_str!("../assets/mail_layout.html");

pub fn mail_source(ty: &str) -> String {
    format!(
        r#"use chyabrung::prelude::*;

#[derive(Serialize)]
pub struct {ty} {{
    pub name: String,
}}

impl Mailable for {ty} {{
    fn subject(&self) -> String {{
        format!("Hello, {{}}!", self.name)
    }}
}}
"#
    )
}

pub fn mail_view() -> &'static str {
    r##"{% extends "layout.html" %}

{% block content %}
<h1 style="margin:0 0 16px;font-size:22px;">Hello, {{ name }}!</h1>
<p style="margin:0 0 16px;">Write your message here.</p>
<p style="margin:0;"><a href="#" style="display:inline-block;background:#18181b;color:#ffffff;padding:10px 18px;border-radius:6px;text-decoration:none;">Open</a></p>
{% endblock %}
"##
}

pub const MAIL_ENV: &str = r#"MAIL_MAILER=log
MAIL_SCHEME=null
MAIL_HOST=127.0.0.1
MAIL_PORT=2525
MAIL_USERNAME=null
MAIL_PASSWORD=null
MAIL_FROM_ADDRESS="hello@example.com"
MAIL_FROM_NAME="${APP_NAME}"
"#;

/// `pub mod <folder>;` in `src/lib.rs` (or `mod <folder>;` in `src/main.rs`), unless it is there.
pub fn declare_mod(folder: &str) -> CliResult {
    for (file, line) in [("src/lib.rs", format!("pub mod {folder};")), ("src/main.rs", format!("mod {folder};"))] {
        let Ok(src) = std::fs::read_to_string(file) else { continue };
        if let Some(new) = with_mod(&src, folder, &line) {
            std::fs::write(file, new).map_err(|e| format!("{file}: {e}"))?;
            crate::util::ok(&format!("added `{line}` to {file}"));
        }
        return Ok(());
    }
    Ok(())
}

/// The source with `line` after its other `mod name;` lines, or `None` when
/// it has the module already. A `mod tests { ... }` is not such a line.
fn with_mod(src: &str, folder: &str, line: &str) -> Option<String> {
    let declared = |l: &str| {
        let (before, name) = l.split_once("mod ")?;
        (before.is_empty() || before.starts_with("pub")).then(|| name.split_once(';').map(|(name, _)| name.to_string()))?
    };
    if src.lines().any(|l| declared(l.trim()).is_some_and(|name| name == folder)) {
        return None;
    }
    let mut lines: Vec<&str> = src.lines().collect();
    let last = lines.iter().rposition(|l| declared(l).is_some());
    // `//!` and `#![...]` have to stay on top.
    let at = last.or_else(|| lines.iter().rposition(|l| l.starts_with("//!") || l.starts_with("#![")));
    lines.insert(at.map_or(0, |i| i + 1), line);
    Some(lines.join("\n") + "\n")
}

const FILESYSTEMS: &str = "use chyabrung::storage::Filesystems;

pub fn filesystems() -> Filesystems {
    Filesystems::from_env()
}
";

/// The disks of the app, created when missing: `src/config/filesystems.rs`.
pub fn setup_storage() -> CliResult {
    let file = Path::new("src/config/filesystems.rs");
    if file.exists() {
        return Ok(());
    }
    write_new(file, FILESYSTEMS)?;
    crate::resource::register_module(Path::new("src/config"), "filesystems", None)?;
    declare_mod("config")?;
    println!("  use it: add `.storage(config::filesystems::filesystems())` to your `App::new()`");
    Ok(())
}

/// What sending mail needs, created when missing: `src/mail/`, the email
/// layout in `templates/mail/` and the `MAIL_*` settings in `.env` files.
pub fn setup_mail() -> CliResult {
    let mod_rs = Path::new("src/mail/mod.rs");
    if !mod_rs.exists() {
        write_new(mod_rs, "")?;
    }
    declare_mod("mail")?;
    let layout = Path::new("templates/mail/layout.html");
    if !layout.exists() {
        write_new(layout, MAIL_LAYOUT)?;
    }
    for env in [".env", ".env.example"] {
        let Ok(src) = std::fs::read_to_string(env) else { continue };
        if src.lines().any(|l| l.trim_start().starts_with("MAIL_MAILER")) {
            continue;
        }
        let sep = if src.is_empty() || src.ends_with("\n\n") {
            ""
        } else if src.ends_with('\n') {
            "\n"
        } else {
            "\n\n"
        };
        std::fs::write(env, format!("{src}{sep}{MAIL_ENV}")).map_err(|e| format!("{env}: {e}"))?;
        crate::util::ok(&format!("added the MAIL_* settings to {env}"));
    }
    Ok(())
}

/// `chy make:mail OrderShipped`: the email in `src/mail/` and its design in `templates/mail/`.
pub fn mail(name: &str) -> CliResult {
    let ty = pascal(name);
    let file = snake(name);
    if ty.is_empty() {
        return Err("give the email a name, e.g. `chy make:mail OrderShipped`".into());
    }
    crate::util::check_name(name, &file)?;
    let view = PathBuf::from(format!("templates/mail/{file}.html"));
    if view.exists() {
        return Err(format!("{} already exists; nothing was created", view.display()));
    }
    if !Path::new("Cargo.toml").exists() {
        return Err("no Cargo.toml here: run `chy make:mail` inside a Chyabrung app".into());
    }
    setup_mail()?;
    write_new(&PathBuf::from(format!("src/mail/{file}.rs")), &mail_source(&ty))?;
    crate::resource::register_module(Path::new("src/mail"), &file, Some(&ty))?;
    write_new(&view, mail_view())?;
    let manifest = std::fs::read_to_string("Cargo.toml").unwrap_or_default();
    if !has_feature(&manifest, "mail") {
        println!("  turn mail on with `chy add mail`");
    }
    println!();
    println!("  send it: Mail::to(&user.email).send({ty} {{ name: user.name.clone() }}).await?;");
    println!("  design:  templates/mail/{file}.html (the struct's fields are its {{{{ variables }}}})");
    Ok(())
}

/// `chy make:notification OrderShipped`: the notification in
/// `src/notifications/`, and the first time also the table.
pub fn notification(name: &str) -> CliResult {
    let ty = pascal(name);
    let file = snake(name);
    if ty.is_empty() {
        return Err("give the notification a name, e.g. `chy make:notification OrderShipped`".into());
    }
    crate::util::check_name(name, &file)?;
    let manifest = std::fs::read_to_string("Cargo.toml").map_err(|_| "no Cargo.toml here: run `chy make:notification` inside a Chyabrung app")?;
    let user = std::fs::read_to_string("src/models/user.rs").map_err(|_| "notifications go to the model `User`, and there is no src/models/user.rs. Make it with `chy make:model User`")?;
    let path = PathBuf::from(format!("src/notifications/{file}.rs"));
    if path.exists() {
        return Err(format!("{} already exists; nothing was created", path.display()));
    }
    let on = crate::util::features(&manifest);
    let missing: Vec<String> = ["notifications", "mail"].into_iter().filter(|f| !on.iter().any(|o| o == f)).map(String::from).collect();
    if !missing.is_empty() {
        crate::add::run_add(&missing, None)?;
    }
    setup_mail()?;
    write_new(&path, &notification_source(&ty))?;
    crate::resource::register_module(Path::new("src/notifications"), &file, Some(&ty))?;
    declare_mod("notifications")?;
    let migrations = std::fs::read_dir("migrations").into_iter().flatten().flatten();
    if !migrations.into_iter().any(|f| f.file_name().to_string_lossy().contains("create_notifications_table")) {
        let ts = crate::util::migration_timestamp();
        write_new(&PathBuf::from(format!("migrations/{ts}_create_notifications_table.rs")), &migration_rs("create_notifications_table"))?;
        crate::resource::rebuild_migrations();
    }
    println!();
    if !user.contains("impl Notifiable for User") && !crate::two_factor::edit("src/models/user.rs", add_notifiable)? {
        println!("  add to src/models/user.rs:\n{NOTIFIABLE}\n");
    }
    println!("  next:    `chy db:migrate` if the table `notifications` is new");
    println!("  send it: user.notify({ty} {{ title: \"Hello\".into() }}).await?;");
    println!("  list:    user.notifications().unread().get().await?;");
    Ok(())
}

const NOTIFIABLE: &str = "impl Notifiable for User {
    fn email(&self) -> Option<String> {
        Some(self.email.clone())
    }
}";

/// Let the `User` of a new app get notifications.
fn add_notifiable(src: &str) -> Option<String> {
    let fits = src.contains("pub email: String") && src.contains("use chyabrung::prelude::*;");
    fits.then(|| format!("{}\n\n{NOTIFIABLE}\n", src.trim_end()))
}

fn notification_source(ty: &str) -> String {
    format!(
        r#"use crate::models::User;
use chyabrung::prelude::*;

pub struct {ty} {{
    pub title: String,
}}

impl Notification<User> for {ty} {{
    fn via(&self, _user: &User) -> Vec<Channel> {{
        vec![Channel::Database, Channel::Mail]
    }}

    fn data(&self, _user: &User) -> JsonValue {{
        json!({{ "title": self.title }})
    }}

    fn mail(&self, _user: &User) -> Result<MailMessage> {{
        Ok(MailMessage::new(&self.title).text(&self.title))
    }}
}}
"#
    )
}

/// `chy make:controller PostController`
pub fn controller(name: &str) -> CliResult {
    let base = snake(name).trim_end_matches("_controller").to_string();
    crate::util::check_name(name, &base)?;
    in_app()?;
    let file = format!("{base}_controller");
    let ty = format!("{}Controller", pascal(&base));
    let table = table_of(&pascal(&base));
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
    let found = crate::resource::finds_controllers(&std::fs::read_to_string("src/routes/api.rs").unwrap_or_default());
    let src = if found { crate::resource::with_address(&src, &table) } else { src };
    write_new(&PathBuf::from(format!("src/controllers/{file}.rs")), &src)?;
    add_mod(Path::new("src/controllers"), &file)?;
    add_line(Path::new("src/controllers"), &format!("pub use {file}::{ty};"))?;
    declare_mod("controllers")?;
    if found {
        println!("  its routes: /api/{table} (`chy routes` lists them)");
    } else {
        println!("  next: add `route.resource(\"/{table}\", {ty});` to `routes` in src/routes/api.rs");
    }
    Ok(())
}

/// `chy make:migration create_posts_table` → returns the base name.
pub fn migration(name: &str) -> CliResult<String> {
    crate::util::check_name(name, &snake(name))?;
    in_app()?;
    let ts = crate::util::migration_timestamp();
    let base = format!("{ts}_{}", snake(name));
    let source = migration_rs(name);
    // The tables of the framework itself stay as they are.
    let ready = READY_MIGRATIONS.iter().any(|(ready, _)| *ready == snake(name));
    let source = if ready { source } else { crate::tenancy::migration(source) };
    write_new(&PathBuf::from(format!("migrations/{base}.rs")), &source)?;
    crate::resource::rebuild_migrations();
    Ok(base)
}

/// The tables that the framework itself reads and writes.
const READY_MIGRATIONS: [(&str, &str); 6] = [
    ("create_sessions_table", include_str!("../starter/migrations/20260101000001_create_sessions_table.rs")),
    ("create_cache_table", include_str!("../assets/migrations/cache.rs")),
    ("create_api_tokens_table", include_str!("../assets/migrations/api_tokens.rs")),
    ("create_two_factor_table", include_str!("../assets/migrations/two_factor.rs")),
    ("create_notifications_table", include_str!("../assets/migrations/notifications.rs")),
    ("create_passkeys_table", include_str!("../assets/migrations/passkeys.rs")),
];

/// A schema-builder migration (`up` / `down`) for a migration name:
/// `create_posts_table`, `add_bio_to_users_table`, or anything else.
pub fn migration_rs(name: &str) -> String {
    let n = snake(name);
    if let Some((_, source)) = READY_MIGRATIONS.iter().find(|(ready, _)| *ready == n) {
        return source.replace("\r\n", "\n");
    }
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
        let lines = |line: fn(&str) -> String| cols.split("_and_").map(line).collect::<String>();
        let add = lines(|col| format!("        table.string(\"{col}\").nullable();\n"));
        let remove = lines(|col| format!("        table.drop_column(\"{col}\");\n"));
        return format!(
            r#"{header}
pub fn up(schema: &mut Schema) {{
    schema.alter("{table}", |table| {{
{add}    }});
}}

pub fn down(schema: &mut Schema) {{
    schema.alter("{table}", |table| {{
{remove}    }});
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
    crate::util::check_name(name, &file)?;
    in_app()?;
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
    declare_mod("middleware")?;
    Ok(())
}

/// `chy make:service Payment`: business logic in `src/services/`.
pub fn service(name: &str) -> CliResult {
    let base = snake(name).trim_end_matches("_service").to_string();
    let ty = format!("{}Service", pascal(&base));
    if base.is_empty() || base == "service" {
        return Err("give the service a name, e.g. `chy make:service Payment`".into());
    }
    crate::util::check_name(name, &base)?;
    in_app()?;
    let file = format!("{base}_service");
    let dir = Path::new("src/services");
    write_new(&dir.join(format!("{file}.rs")), &service_source(&ty))?;
    crate::resource::register_module(dir, &file, Some(&ty))?;
    declare_mod("services")?;
    crate::module::register_state(&format!("services::{ty}::new()"))?;
    println!();
    println!("  use it: take `State({base}): State<{ty}>` in a handler");
    Ok(())
}

fn service_source(ty: &str) -> String {
    format!(
        r#"use chyabrung::prelude::*;

#[derive(Debug, Clone, Default)]
pub struct {ty};

impl {ty} {{
    pub fn new() -> Self {{
        Self
    }}

    pub async fn handle(&self) -> Result<()> {{
        Ok(())
    }}
}}
"#
    )
}

/// `chy make:job SendWelcomeEmail`: the job, and the first time also the feature it needs.
pub fn job(name: &str) -> CliResult {
    let file = snake(name);
    crate::util::check_name(name, &file)?;
    let manifest = std::fs::read_to_string("Cargo.toml").map_err(|_| "no Cargo.toml here: run `chy make:job` inside a Chyabrung app")?;
    let path = PathBuf::from(format!("src/jobs/{file}.rs"));
    if path.exists() {
        return Err(format!("{} already exists; nothing was created", path.display()));
    }
    if !has_feature(&manifest, "jobs") {
        crate::add::run_add(&["jobs".into()], None)?;
    }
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
    write_new(&path, &src)?;
    add_mod(Path::new("src/jobs"), &file)?;
    declare_mod("jobs")?;
    Ok(())
}

const VIEW_LAYOUT: &str = r#"<!doctype html>
<html lang="{{ locale }}" data-theme="{{ theme }}">
<head>
    <meta charset="utf-8">
    <meta name="viewport" content="width=device-width, initial-scale=1">
    <title>{% block title %}Home{% endblock %}</title>
    <link rel="stylesheet" href="/assets/app.css">
</head>
<body>
    {% block content %}{% endblock %}
</body>
</html>
"#;

pub fn view_source(name: &str) -> String {
    let title = name.replace(['.', '-', '_'], " ");
    let title = title[..1].to_uppercase() + &title[1..];
    format!(
        "{{% extends \"layouts.app\" %}}\n\n{{% block title %}}{title}{{% endblock %}}\n\n{{% block content %}}\n    <h1>{title}</h1>\n{{% endblock %}}\n"
    )
}

const EDITOR_SETTINGS: &str = include_str!("../starter/.vscode/settings.json");
fn live_source(ty: &str, file: &str) -> String {
    format!(
        r#"use chyabrung::prelude::*;

#[live]
pub struct {ty} {{
    count: i64,
}}

#[live]
impl {ty} {{
    async fn add(&mut self, n: i64) {{
        self.count += n;
    }}

    async fn render(&self) -> View {{
        view("live.{file}", ())
    }}
}}
"#
    )
}

fn live_view(title: &str) -> String {
    format!(
        "{{% extends \"layouts.app\" %}}\n\n{{% block title %}}{title}{{% endblock %}}\n\n{{% block content %}}\n    <h1>{title}</h1>\n    <button chy:click=\"add(1)\">Clicked {{{{ count }}}} times</button>\n{{% endblock %}}\n"
    )
}

/// `chy make:live TodoList`: a live page in `src/live/` and its view in `views/live/`.
pub fn live(name: &str) -> CliResult {
    let (ty, file) = (pascal(name), snake(name));
    if ty.is_empty() || !ty.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return Err("give the live page a name, e.g. `chy make:live TodoList`".into());
    }
    crate::util::check_name(name, &file)?;
    let manifest = std::fs::read_to_string("Cargo.toml")
        .map_err(|_| "no Cargo.toml here: run `chy make:live` inside a Chyabrung app")?;
    let page = PathBuf::from(format!("views/live/{file}.chy.rs"));
    if page.exists() {
        return Err(format!(
            "{} already exists; nothing was created",
            page.display()
        ));
    }
    write_new(
        &PathBuf::from(format!("src/live/{file}.rs")),
        &live_source(&ty, &file),
    )?;
    crate::resource::register_module(Path::new("src/live"), &file, Some(&ty))?;
    declare_mod("live")?;
    let title = file.replace('_', " ");
    write_new(
        &page,
        &live_view(&(title[..1].to_uppercase() + &title[1..])),
    )?;
    let layout = Path::new("views/layouts/app.chy.rs");
    if !layout.exists() {
        write_new(layout, VIEW_LAYOUT)?;
    }
    highlight_views()?;
    if !has_feature(&manifest, "auth") {
        println!("  live pages need sessions: run `chy add auth`");
    }
    println!(
        "  next: `use crate::live::{ty};` and `route.live(\"/{}\", {ty});` in your routes",
        file.replace('_', "-")
    );
    Ok(())
}

/// Tell VS Code that views are HTML; by their ending it takes them for Rust.
pub fn highlight_views() -> CliResult {
    let settings = Path::new(".vscode/settings.json");
    match std::fs::read_to_string(settings) {
        Err(_) => write_new(settings, EDITOR_SETTINGS)?,
        Ok(s) if s.contains("views/**/*.chy.rs") => {}
        Ok(_) => println!("  to color views as HTML in VS Code, add to .vscode/settings.json:\n      \"files.associations\": {{ \"**/views/**/*.chy.rs\": \"html\" }}"),
    }
    Ok(())
}

/// `chy make:view posts.index`: `views/posts/index.chy.rs`, and the layout
/// `views/layouts/app.chy.rs` when there is none.
pub fn view(name: &str) -> CliResult {
    let name = name.trim_end_matches(".chy.rs").replace(['/', '\\'], ".");
    let valid = |p: &str| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if !name.split('.').all(valid) {
        return Err("a view name has letters, numbers, - and _, with dots for folders, e.g. `chy make:view posts.index`".into());
    }
    in_app()?;
    write_new(&PathBuf::from(format!("views/{}.chy.rs", name.replace('.', "/"))), &view_source(&name))?;
    let layout = Path::new("views/layouts/app.chy.rs");
    if !layout.exists() {
        write_new(layout, VIEW_LAYOUT)?;
    }
    highlight_views()?;
    println!("  show it with `view(\"{name}\", data! {{ }})` in a handler, or `route.view(\"/{}\", \"{name}\")`", name.replace('.', "/"));
    Ok(())
}

/// `chy make:seeder users`
pub fn seeder(name: &str) -> CliResult {
    let n = snake(name);
    if n.is_empty() || !n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err("give the seeder a name with letters, digits and `_`, e.g. `chy make:seeder users`".into());
    }
    in_app()?;
    write_new(
        &PathBuf::from(format!("database/seeds/{n}.sql")),
        &format!("-- Seed data for {n}\n-- INSERT INTO {n} (name) VALUES ('example');\n"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notifications_fit_a_new_app() {
        let user = add_notifiable(&include_str!("../starter/src/models/user.rs").replace("\r\n", "\n")).unwrap();
        syn::parse_file(&user).unwrap();
        assert!(user.contains("impl Notifiable for User") && add_notifiable("struct User;").is_none());
        let made = notification_source("OrderShipped");
        syn::parse_file(&made).unwrap();
        assert!(made.contains("impl Notification<User> for OrderShipped") && !made.contains("//"));
        assert!(migration_rs("create_notifications_table").contains("read_at"));
    }

    #[test]
    fn modules_go_next_to_the_others() {
        let add = |src: &str| with_mod(src, "jobs", "pub mod jobs;");
        let tests = "#[cfg(test)]\nmod tests {\n    use super::*;\n}\n";
        assert_eq!(add(&format!("pub mod models;\n\n{tests}")).unwrap(), format!("pub mod models;\npub mod jobs;\n\n{tests}"));
        assert_eq!(add(&format!("//! My app.\n#![forbid(unsafe_code)]\n{tests}")).unwrap(), format!("//! My app.\n#![forbid(unsafe_code)]\npub mod jobs;\n{tests}"));
        assert_eq!(add("").unwrap(), "pub mod jobs;\n");
        for there in ["pub mod jobs;", "mod jobs;", "pub(crate) mod jobs; // work"] {
            assert!(add(there).is_none(), "{there}");
        }
        assert!(add("// mod jobs;").is_some());
    }

    #[test]
    fn view_sources() {
        let v = view_source("posts.index");
        assert!(v.starts_with("{% extends \"layouts.app\" %}") && v.contains("<h1>Posts index</h1>"), "{v}");
        assert!(view("../x").is_err() && view("a b").is_err() && view("").is_err());
    }

    #[test]
    fn live_sources() {
        let src = live_source("TodoList", "todo_list");
        assert!(
            src.contains("pub struct TodoList {") && src.contains("view(\"live.todo_list\", ())"),
            "{src}"
        );
        let html = live_view("Todo list");
        assert!(
            html.contains("<button chy:click=\"add(1)\">Clicked {{ count }} times</button>"),
            "{html}"
        );
        assert!(live("").is_err() && live("1x").is_err());
    }

    #[test]
    fn mail_templates() {
        let src = mail_source("OrderShipped");
        assert!(src.contains("pub struct OrderShipped {") && src.contains("impl Mailable for OrderShipped {"), "{src}");
        assert!(src.contains("format!(\"Hello, {}!\", self.name)"), "{src}");
        assert!(mail_view().starts_with("{% extends \"layout.html\" %}"));
        assert!(MAIL_LAYOUT.contains("{% block content %}"));
    }

    #[test]
    fn model_and_migration_templates() {
        let rs = migration_rs("create_blog_posts_table");
        assert!(rs.contains("schema.create(\"blog_posts\", |table| {"));
        assert!(rs.contains("schema.drop_if_exists(\"blog_posts\")"));
        let rs = migration_rs("add_bio_to_users_table");
        assert!(rs.contains("schema.alter(\"users\"") && rs.contains("table.string(\"bio\").nullable()") && rs.contains("table.drop_column(\"bio\")"));
        let rs = migration_rs("add_bio_and_birth_date_to_users_table");
        for column in ["bio", "birth_date"] {
            assert!(rs.contains(&format!("        table.string(\"{column}\").nullable();\n")) && rs.contains(&format!("        table.drop_column(\"{column}\");\n")), "{rs}");
        }
        syn::parse_file(&rs).unwrap();
        assert!(migration_rs("tweak_things").contains("pub fn up(schema: &mut Schema)"));
        for (name, column) in [("Sessions", "user_id"), ("Cache", "cache_key"), ("ApiTokens", "token_hash"), ("TwoFactor", "secret"), ("Passkeys", "handle")] {
            let rs = migration_rs(&format!("Create{name}Table"));
            assert!(rs.starts_with("use chyabrung::db::Schema;\n") && rs.contains(&format!("(\"{column}\")")), "{rs}");
        }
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
    in_app()?;
    let ts = crate::util::migration_timestamp();
    write_new(&PathBuf::from(format!("migrations/{ts}_add_search_to_{table}.rs")), &src)?;
    crate::resource::rebuild_migrations();
    println!("  next: add `searchable = \"{}\"` to the model's #[model(...)] and run `chy db:migrate`", cols.join(", "));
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
