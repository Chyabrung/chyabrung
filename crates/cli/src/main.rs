//! `chy` — the Chyabrung command line tool.

#![forbid(unsafe_code)]

mod add;
mod assets;
mod auth;
mod build;
mod check;
mod cache;
mod db;
mod deploy;
mod diagram;
mod dev;
mod docker;
mod doctor;
mod inspect;
mod maintenance;
mod messages;
mod make;
mod mcp;
mod module;
mod new;
mod optimize;
mod plugin;
mod policy;
mod queue;
mod react;
mod resource;
mod upgrade;
mod routes;
mod schedule;
mod schema_check;
mod tenancy;
mod scripts;
mod test;
mod api_tokens;
mod lang;
mod passkeys;
mod two_factor;
mod ui;
mod util;

use chyabrung_source as source;
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "chy", version, about = "▐╳╳▌ Chyabrung — build with rhythm", propagate_version = true)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Create a new app
    New {
        /// App name (directory)
        name: String,
        /// Path to a local Chyabrung checkout to depend on
        #[arg(long)]
        chyabrung_path: Option<String>,
    },
    /// Turn on framework features in Cargo.toml, or add components (e.g. `chy add ui auth postgres`)
    Add {
        /// Features to enable; run `chy add --list` to see them
        features: Vec<String>,
        /// List the available features
        #[arg(long)]
        list: bool,
        /// For tenancy: where the data of the tenants lives (without it, you are asked)
        #[arg(long)]
        by: Option<tenancy::By>,
    },
    /// Run the dev server with hot reload
    Dev {
        /// Extra cargo features
        #[arg(long)]
        features: Option<String>,
        /// Rebuild faster by leaving out debug symbols
        #[arg(long)]
        turbo: bool,
        /// Live-reload port
        #[arg(long, default_value_t = 35729)]
        reload_port: u16,
    },
    /// Run the app's tests
    Test {
        /// Only run tests whose name contains this
        filter: Option<String>,
        /// Show how much of the code the tests cover (needs cargo-llvm-cov)
        #[arg(long)]
        coverage: bool,
        /// Save the snapshots again, after a change you meant to make
        #[arg(long)]
        update_snapshots: bool,
        /// Build the app like for production, for load tests
        #[arg(long)]
        release: bool,
        /// Extra cargo features
        #[arg(long)]
        features: Option<String>,
        /// Arguments for the test program, e.g. `-- --nocapture`
        #[arg(last = true)]
        args: Vec<String>,
    },
    /// Optimized release build (binary, CSS, Rust scripts, compressed files, optional static export)
    Build {
        /// Build for production; this is what `chy build` always does
        #[arg(long)]
        release: bool,
        /// Also pre-render pages to dist/site
        #[arg(long = "static")]
        static_site: bool,
        /// Only compile the Rust scripts of the views and compress the files
        #[arg(long)]
        scripts: bool,
    },
    /// Generate a model (use --migration to add a migration)
    #[command(name = "make:model")]
    MakeModel {
        /// e.g. `Comment`
        name: String,
        /// Columns, e.g. "body:text,post_id:int,approved:bool,note:string?"
        /// (types: string, text, int, float, decimal, bool, date, bs_date, timestamp, uuid, json; `?` = optional)
        #[arg(short, long)]
        fields: Option<String>,
        /// Also create the migration for its table
        #[arg(short, long)]
        migration: bool,
    },
    /// Generate a controller (`#[controller]` with CRUD handlers)
    #[command(name = "make:controller")]
    MakeController { name: String },
    /// Generate a request: a validated input type in `src/requests/`
    #[command(name = "make:request")]
    MakeRequest {
        /// e.g. `Post` (makes `PostRequest`)
        name: String,
        /// Fields, e.g. "title,body:text,published:bool,note:string?"
        /// (types: string, text, int, float, decimal, bool, date, bs_date, timestamp, uuid, json; `?` = optional). Default: "name:string"
        #[arg(short, long)]
        fields: Option<String>,
    },
    /// Generate an API resource: how a model looks as JSON, in `src/responses/`
    #[command(name = "make:response")]
    MakeResponse {
        /// The model, e.g. `Post` (makes `PostResource`)
        name: String,
    },
    /// Generate a full resource: model, migration, request, response, controller, route and test
    #[command(name = "make:resource")]
    MakeResource {
        /// e.g. `Comment`
        name: String,
        /// Columns, e.g. "body:text,post_id:int,approved:bool,note:string?"
        /// (types: string, text, int, float, decimal, bool, date, bs_date, timestamp, uuid, json; `?` = optional). Default: "name:string"
        #[arg(short, long)]
        fields: Option<String>,
    },
    /// Generate a migration with `up` / `down` (`create_posts_table` and `add_bio_to_users_table` are pre-filled)
    #[command(name = "make:migration")]
    MakeMigration { name: String },
    /// Generate a migration that adds a full-text search index (for `Model::search`)
    #[command(name = "make:search")]
    MakeSearch {
        /// Table, e.g. `posts`
        table: String,
        /// Columns to search, e.g. "title,body"
        #[arg(short, long)]
        columns: String,
    },
    /// Generate a middleware
    #[command(name = "make:middleware")]
    MakeMiddleware { name: String },
    /// Generate a policy: who may view, create, update and delete a model
    #[command(name = "make:policy")]
    MakePolicy {
        /// The model, e.g. `Post` (makes `PostPolicy` in `src/policies/`)
        name: String,
    },
    /// Generate a service: business logic shared by controllers, in `src/services/`
    #[command(name = "make:service")]
    MakeService {
        /// e.g. `Payment` (makes `PaymentService`)
        name: String,
    },
    /// Generate a repository: the queries of a model in one place, in `src/repositories/`
    #[command(name = "make:repository")]
    MakeRepository {
        /// The model, e.g. `Post` (makes `PostRepository`)
        name: String,
    },
    /// Generate a module: everything about one subject in one folder, in `src/modules/`
    #[command(name = "make:module")]
    MakeModule {
        /// e.g. `Orders`
        name: String,
        /// Columns, like for `make:resource`, e.g. "title,total:int,paid:bool"
        #[arg(short, long)]
        fields: Option<String>,
        /// Also make a repository, which the service uses for all queries
        #[arg(short, long)]
        repository: bool,
    },
    /// Generate a background job
    #[command(name = "make:job")]
    MakeJob { name: String },
    /// Generate an email: a struct in src/mail/ and its design in templates/mail/
    #[command(name = "make:mail")]
    MakeMail {
        /// e.g. `OrderShipped`
        name: String,
    },
    /// Generate a notification in src/notifications/: by email, on your site, or your own channel
    #[command(name = "make:notification")]
    MakeNotification {
        /// e.g. `OrderShipped`
        name: String,
    },
    /// Generate a plugin in plugins/: a part of the app that others can use too
    #[command(name = "make:plugin")]
    MakePlugin {
        /// e.g. `Reports`
        name: String,
    },
    /// Generate a view: `posts.index` creates views/posts/index.chy.rs
    #[command(name = "make:view")]
    MakeView { name: String },
    /// Generate a live page: `TodoList` creates src/live/todo_list.rs and its view
    #[command(name = "make:live")]
    MakeLive { name: String },
    /// Create the schedule: `src/schedule.rs`, for tasks that run at certain times
    #[command(name = "make:schedule")]
    MakeSchedule,
    /// Create `src/messages.rs`: what this app answers and listens to as a service
    #[command(name = "make:messages")]
    MakeMessages,
    /// Create a React component, e.g. `chy make:react Chart`
    #[command(name = "make:react")]
    MakeReact { name: String },
    /// Add two-factor authentication (authenticator apps and recovery codes)
    #[command(name = "make:two-factor")]
    MakeTwoFactor,
    /// Add an API for register, login, password reset and email verification
    #[command(name = "make:auth")]
    MakeAuth,
    /// Add passkeys: log in with a fingerprint or face
    #[command(name = "make:passkeys")]
    MakePasskeys,
    /// Add API tokens that users make and revoke themselves
    #[command(name = "make:api-tokens")]
    MakeApiTokens,
    /// Create a language file, e.g. `chy make:lang ne`
    #[command(name = "make:lang")]
    MakeLang {
        /// The language code: `ne`, `en`, `pt-BR`
        code: String,
    },
    /// Generate a seeder SQL file
    #[command(name = "make:seeder")]
    MakeSeeder { name: String },
    /// Put the app into maintenance mode: a 503 "back soon" page (admins and the bypass URL get through)
    Down {
        /// Message shown to visitors
        #[arg(short, long)]
        message: Option<String>,
        /// Seconds clients should wait before retrying (Retry-After header)
        #[arg(long)]
        retry: Option<u64>,
        /// Bypass path: opening /<secret> lets you use the site (default: random)
        #[arg(long)]
        secret: Option<String>,
        /// Don't create a bypass URL
        #[arg(long, conflicts_with = "secret")]
        no_secret: bool,
        /// Let an IP address through (repeatable)
        #[arg(long)]
        allow: Vec<String>,
    },
    /// End maintenance mode
    Up,
    /// Move this app to the chyabrung version matching this `chy` (edits Cargo.toml, updates Cargo.lock)
    Upgrade {
        /// Also move to a new major version (1 to 2), which can need changes in your code
        #[arg(long)]
        major: bool,
    },
    /// Install the latest `chy` (works even while another `chy dev` is running)
    #[command(name = "self-update")]
    SelfUpdate,
    /// Run pending migrations
    #[command(name = "db:migrate")]
    DbMigrate {
        /// The database of every tenant, not the one of the app
        #[arg(long)]
        tenants: bool,
    },
    /// Roll back the last batch of migrations
    #[command(name = "db:rollback")]
    DbRollback {
        /// How many batches to undo
        #[arg(long, default_value_t = 1)]
        step: u32,
        /// The database of every tenant, not the one of the app
        #[arg(long)]
        tenants: bool,
    },
    /// Show migration status
    #[command(name = "db:status")]
    DbStatus {
        /// The database of every tenant, not the one of the app
        #[arg(long)]
        tenants: bool,
    },
    /// Drop every table, then run all migrations
    #[command(name = "db:fresh")]
    DbFresh {
        /// Allow it when APP_ENV is production
        #[arg(long)]
        force: bool,
    },
    /// Roll back every migration (runs each `down`), then run them all again
    #[command(name = "db:refresh")]
    DbRefresh {
        /// Allow it when APP_ENV is production
        #[arg(long)]
        force: bool,
    },
    /// Run seeders (database/seeds/*.sql, then src/bin/seed.rs if present)
    #[command(name = "db:seed")]
    DbSeed,
    /// Add a tenant, and create its database if each tenant has one
    #[command(name = "tenant:create")]
    TenantCreate {
        /// The start of its address: `acme` for acme.example.com
        slug: String,
        /// The name to show (default: the same)
        #[arg(long)]
        name: Option<String>,
    },
    /// Remove every value from the cache (default: the CACHE_STORE store)
    #[command(name = "cache:clear")]
    CacheClear {
        /// Store to clear: file, database, redis, memcached, failover
        store: Option<String>,
    },
    /// Remove expired values from the cache (default: the CACHE_STORE store)
    #[command(name = "cache:prune")]
    CachePrune {
        /// Store to prune: file, database, failover
        store: Option<String>,
    },
    /// List the jobs that ran out of attempts
    #[command(name = "queue:failed")]
    QueueFailed {
        /// The app uses the Redis queue (REDIS_URL) instead of the database queue
        #[arg(long)]
        redis: bool,
    },
    /// Put a failed job back on its queue, or all of them with `all`
    #[command(name = "queue:retry")]
    QueueRetry {
        /// Job ids from `chy queue:failed`, or `all`
        #[arg(required = true)]
        ids: Vec<String>,
        /// The app uses the Redis queue (REDIS_URL) instead of the database queue
        #[arg(long)]
        redis: bool,
    },
    /// Delete a failed job
    #[command(name = "queue:forget")]
    QueueForget {
        /// Job ids from `chy queue:failed`
        #[arg(required = true)]
        ids: Vec<String>,
        /// The app uses the Redis queue (REDIS_URL) instead of the database queue
        #[arg(long)]
        redis: bool,
    },
    /// Delete every failed job
    #[command(name = "queue:flush")]
    QueueFlush {
        /// The app uses the Redis queue (REDIS_URL) instead of the database queue
        #[arg(long)]
        redis: bool,
    },
    /// Generate APP_KEY in .env
    #[command(name = "key:generate")]
    KeyGenerate {
        /// Print instead of writing .env
        #[arg(long)]
        show: bool,
    },
    /// Print the scheduled tasks and when each runs next
    #[command(name = "schedule:list")]
    ScheduleList {
        /// Extra cargo features
        #[arg(long)]
        features: Option<String>,
        /// Print JSON instead of a table
        #[arg(long)]
        json: bool,
    },
    /// Run one scheduled task now, e.g. `chy schedule:run clean_up`
    #[command(name = "schedule:run")]
    ScheduleRun {
        name: String,
        /// Extra cargo features
        #[arg(long)]
        features: Option<String>,
    },
    /// Print every route: method, path, name and middleware
    Routes {
        /// Extra cargo features
        #[arg(long)]
        features: Option<String>,
        /// Print JSON instead of a table
        #[arg(long)]
        json: bool,
    },
    /// Find mistakes in the views: syntax, missing views, unknown filters, functions and routes
    Check {
        /// Extra cargo features
        #[arg(long)]
        features: Option<String>,
        /// Print JSON instead of text
        #[arg(long)]
        json: bool,
    },
    /// Show what the app is made of: settings, models, controllers, views, migrations...
    Inspect {
        /// Print JSON instead of text
        #[arg(long)]
        json: bool,
    },
    /// Tools for AI agents: an MCP server on stdin and stdout
    Mcp,
    /// Check the setup: APP_KEY, database, migrations, port and tools
    Doctor,
    /// Show the app as a diagram: `chy diagram er` for its tables (first run `chy add diagram`)
    #[command(disable_help_flag = true, disable_version_flag = true)]
    Diagram {
        /// Which diagram, and its options
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Find what could be faster: queries in loops, missing indexes, unused handlers and dependencies
    Optimize,
    /// Generate a Dockerfile, .dockerignore and docker-compose.yml (the app and the services it uses)
    Docker {
        /// Overwrite existing files
        #[arg(long)]
        force: bool,
    },
    /// Deploy the app: build it, check its settings, migrate and switch to the new version once it is healthy
    Deploy {
        /// Where to deploy (default: `target` in [deploy] of chyabrung.toml, or docker)
        #[arg(short, long, value_enum)]
        target: Option<deploy::config::Target>,
        /// Show what would happen without changing anything
        #[arg(long)]
        dry_run: bool,
    },
    /// Go back to the release before the live one
    #[command(name = "deploy:rollback")]
    DeployRollback {
        /// Where the app is deployed (default: like `chy deploy`)
        #[arg(short, long, value_enum)]
        target: Option<deploy::config::Target>,
        /// The release to go back to (see `chy deploy:releases`)
        #[arg(long)]
        to: Option<String>,
        /// Also undo this many batches of migrations (each deploy with new migrations is one batch)
        #[arg(long, value_name = "BATCHES", default_value_t = 0)]
        migrations: u32,
        /// Show what would happen without changing anything
        #[arg(long)]
        dry_run: bool,
    },
    /// List the releases you can roll back to
    #[command(name = "deploy:releases")]
    DeployReleases {
        /// Where the app is deployed (default: like `chy deploy`)
        #[arg(short, long, value_enum)]
        target: Option<deploy::config::Target>,
    },
}

/// Windows gives the first thread 1 MB, too little for this many commands.
const STACK: usize = 16 * 1024 * 1024;

fn main() {
    let started = std::thread::Builder::new().name("chy".into()).stack_size(STACK).spawn(command);
    match started.map(|thread| thread.join()) {
        Ok(Ok(())) => {}
        // The panic is printed already.
        Ok(Err(_)) => std::process::exit(101),
        Err(e) => {
            eprintln!("\x1b[31merror:\x1b[0m chy can't start: {e}");
            std::process::exit(1);
        }
    }
}

fn command() {
    upgrade::cleanup_old_exe();
    let cli = Cli::parse();
    let result = match cli.cmd {
        Cmd::New { name, chyabrung_path } => new::run(&name, chyabrung_path.as_deref()),
        Cmd::Add { features, list, by } => if list { add::list() } else { add::run_add(&features, by) },
        Cmd::Dev { features, turbo, reload_port } => dev::run(features.as_deref(), turbo, reload_port),
        Cmd::Test { filter, coverage, update_snapshots, release, features, args } => {
            test::run(test::TestOptions { filter, coverage, update_snapshots, release, features, args })
        }
        Cmd::Build { release: _, static_site, scripts } => build::run(static_site, scripts),
        Cmd::MakeModel { name, fields, migration } => make::model(&name, fields.as_deref(), migration),
        Cmd::MakeController { name } => make::controller(&name),
        Cmd::MakeResource { name, fields } => resource::run(&name, fields.as_deref()),
        Cmd::MakeRequest { name, fields } => resource::request(&name, fields.as_deref()),
        Cmd::MakeResponse { name } => resource::response(&name),
        Cmd::MakeMigration { name } => make::migration(&name).map(|_| ()),
        Cmd::MakeSearch { table, columns } => make::search(&table, &columns),
        Cmd::MakeMiddleware { name } => make::middleware(&name),
        Cmd::MakePolicy { name } => policy::run(&name),
        Cmd::MakeService { name } => make::service(&name),
        Cmd::MakeRepository { name } => module::repository(&name),
        Cmd::MakeModule { name, fields, repository } => module::run(&name, fields.as_deref(), repository),
        Cmd::MakeJob { name } => make::job(&name),
        Cmd::MakeMail { name } => make::mail(&name),
        Cmd::MakeNotification { name } => make::notification(&name),
        Cmd::MakePlugin { name } => plugin::make(&name),
        Cmd::MakeView { name } => make::view(&name),
        Cmd::MakeLive { name } => make::live(&name),
        Cmd::MakeReact { name } => react::make(&name),
        Cmd::MakeSchedule => schedule::make(),
        Cmd::MakeMessages => messages::make(),
        Cmd::MakeTwoFactor => two_factor::run(),
        Cmd::MakeAuth => auth::run(),
        Cmd::MakePasskeys => passkeys::run(),
        Cmd::MakeApiTokens => api_tokens::run(),
        Cmd::MakeLang { code } => lang::run(&code),
        Cmd::MakeSeeder { name } => make::seeder(&name),
        Cmd::Down { message, retry, secret, no_secret, allow } => {
            maintenance::down(maintenance::DownOptions { message, retry, secret, no_secret, allow })
        }
        Cmd::Up => maintenance::up(),
        Cmd::Upgrade { major } => upgrade::upgrade(major),
        Cmd::SelfUpdate => upgrade::self_update(),
        Cmd::TenantCreate { slug, name } => tenancy::create(&slug, name.as_deref()),
        Cmd::DbMigrate { tenants } => db::migrate(tenants),
        Cmd::DbRollback { step, tenants } => db::rollback(step, tenants),
        Cmd::DbStatus { tenants } => db::status(tenants),
        Cmd::DbFresh { force } => db::fresh(force),
        Cmd::DbRefresh { force } => db::refresh(force),
        Cmd::DbSeed => db::seed(),
        Cmd::CacheClear { store } => cache::clear(store.as_deref()),
        Cmd::CachePrune { store } => cache::prune(store.as_deref()),
        Cmd::QueueFailed { redis } => queue::failed(redis),
        Cmd::QueueRetry { ids, redis } => queue::retry(&ids, redis),
        Cmd::QueueForget { ids, redis } => queue::forget(&ids, redis),
        Cmd::QueueFlush { redis } => queue::flush(redis),
        Cmd::KeyGenerate { show } => util::key_generate(show),
        Cmd::ScheduleList { features, json } => schedule::list(features.as_deref(), json),
        Cmd::ScheduleRun { name, features } => schedule::run(&name, features.as_deref()),
        Cmd::Routes { features, json } => routes::run(features.as_deref(), json),
        Cmd::Check { features, json } => check::run(features.as_deref(), json),
        Cmd::Inspect { json } => inspect::run(json),
        Cmd::Mcp => mcp::run(),
        Cmd::Doctor => doctor::run(),
        Cmd::Diagram { args } => diagram::run(&args),
        Cmd::Optimize => optimize::run(),
        Cmd::Docker { force } => docker::run(force),
        Cmd::Deploy { target, dry_run } => deploy::run(target, dry_run),
        Cmd::DeployRollback { target, to, migrations, dry_run } => deploy::rollback(target, to.as_deref(), migrations, dry_run),
        Cmd::DeployReleases { target } => deploy::releases(target),
    };
    if let Err(e) = result {
        eprintln!("\x1b[31merror:\x1b[0m {e}");
        std::process::exit(1);
    }
}
