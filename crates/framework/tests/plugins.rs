//! Plugins: state, routes, middleware, views and migrations from another crate.

use chyabrung::plugin::{self, PluginViews};
use chyabrung::prelude::*;
use chyabrung_testing::{test_db_with, TestClient};

struct Reports {
    title: &'static str,
}

impl Plugin for Reports {
    fn name(&self) -> &'static str {
        "reports"
    }

    fn views(&self) -> PluginViews {
        plugin::views!("tests/fixtures/plugin/views")
    }

    fn setup(self, app: App) -> App {
        app.state(self.title).middleware(request_id()).routes(|route| {
            route.get("/reports", |State(title): State<&'static str>| async move { view("reports::index", data! { title }) });
            route.get("/broken", || async { view("reports::broken", ()) });
            route.get("/gone", || async { view("reports::gone", ()) });
        })
    }
}

/// A plugin with nothing but a name.
struct Named(&'static str);

impl Plugin for Named {
    fn name(&self) -> &'static str {
        self.0
    }

    fn setup(self, app: App) -> App {
        app
    }
}

struct Scripted;

impl Plugin for Scripted {
    fn name(&self) -> &'static str {
        "scripted"
    }

    fn views(&self) -> PluginViews {
        &[("index", "<script lang=\"rust\">fn main() {}</script>")]
    }

    fn setup(self, app: App) -> App {
        app
    }
}

fn migrator() -> Migrator {
    chyabrung::db::migrations!("tests/fixtures/plugin/migrations").for_plugin("reports")
}

#[chyabrung::test]
async fn adds_routes_state_middleware_and_views() {
    let c = TestClient::new(App::bare().views(Views::new("no/such/folder").share("site", "Mine")).plugin(Reports { title: "All reports" }));
    let page = c.get("/reports").html().send().await;
    assert!(page.header("x-request-id").is_some());
    page.assert_ok().assert_see("<h1>All reports</h1>").assert_see("plugin row");
}

#[chyabrung::test]
async fn an_app_changes_one_view() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("plugins/reports/parts")).unwrap();
    std::fs::write(dir.path().join("plugins/reports/parts/row.chy.rs"), "<p>my row of {{ site }}</p>").unwrap();
    let c = TestClient::new(App::bare().plugin(Reports { title: "All" }).views(Views::new(dir.path()).share("site", "Mine")));
    c.get("/reports").html().send().await.assert_ok().assert_see("<h1>All</h1>").assert_see("my row of Mine").assert_dont_see("plugin row");
}

#[chyabrung::test]
async fn says_what_is_wrong_in_a_view() {
    let app = App::bare().plugin(Reports { title: "All" }).into_service().unwrap();
    app.scope(async {
        let error = |name: &str| view(name, ()).render().unwrap_err().message().to_string();
        let broken = error("reports::broken");
        assert!(broken.contains("`reports::broken` of a plugin, line 2") && broken.contains("{{ nothing.here }}"), "{broken}");
        assert!(error("reports::gone").contains("the plugin has reports::broken, reports::index, reports::parts.row"));
        assert!(error("other::index").contains("no plugin `other`"));
        assert!(error("../x::index").contains("not a view name"));
    })
    .await;
}

#[test]
fn mistakes_stop_the_app_with_a_reason() {
    let problem = |app: App| app.into_service().unwrap_err().message().to_string();
    assert!(problem(App::bare().plugin(Reports { title: "a" }).plugin(Reports { title: "b" })).contains("`reports` is added twice"));
    assert!(problem(App::bare().plugin(Named("My Plugin"))).contains("small letters"));
    assert!(problem(App::bare().plugin(Scripted)).contains("use JavaScript"));
    assert!(App::bare().plugin(Named("a")).plugin(Named("b")).into_service().is_ok());
}

#[chyabrung::test]
async fn migrations_run_with_those_of_the_app() {
    fn pages(schema: &mut Schema) {
        schema.create("pages", |t| {
            t.id();
            t.foreign_id("report_id").constrained();
        });
    }
    fn no_pages(schema: &mut Schema) {
        schema.drop_if_exists("pages");
    }
    let all = Migrator::new().add("20260110000000_create_pages_table", pages, no_pages).with(migrator());
    let db = test_db_with(&all).await;
    let names: Vec<String> = all.status(&db).await.unwrap().into_iter().filter(|m| m.batch.is_some()).map(|m| m.name).collect();
    assert_eq!(names, ["reports::20260105000000_create_reports_table", "20260110000000_create_pages_table"]);
    db.table("reports").insert(&json!({ "title": "One" })).await.unwrap();

    let without = Migrator::new().add("20260110000000_create_pages_table", pages, no_pages);
    let error = without.rollback(&db).await.unwrap_err();
    assert!(error.message().contains("plugin `reports`"), "{error}");
    assert!(all.run(&db).await.unwrap().len() == 1);
    assert_eq!(all.rollback_steps(&db, 2).await.unwrap().len(), 2);
}
