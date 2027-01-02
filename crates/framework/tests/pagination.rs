//! Lists in pages. Always run on SQLite; also on real servers when
//! `CHY_TEST_POSTGRES_URL` / `CHY_TEST_MYSQL_URL` are set (the tables
//! `pg_teams` and `pg_users` are dropped and recreated).

use chyabrung::db::Dialect;
use chyabrung::prelude::*;
use chyabrung_testing::TestClient;
use std::collections::BTreeSet;

#[model(table = "pg_users")]
struct User {
    id: i64,
    team_id: i64,
    name: String,
    created_at: Option<Timestamp>,
}

/// The tests share their tables, so only one runs at a time.
static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn databases() -> Vec<Db> {
    let mut all = vec![Db::memory().await.unwrap()];
    for name in ["CHY_TEST_POSTGRES_URL", "CHY_TEST_MYSQL_URL"] {
        match std::env::var(name) {
            Ok(url) => all.push(Db::connect(&url).await.unwrap()),
            _ => eprintln!("skipped: set {name}"),
        }
    }
    for db in &all {
        let mut s = Schema::new(db.dialect());
        s.drop_if_exists("pg_users");
        s.drop_if_exists("pg_teams");
        s.create("pg_teams", |t| {
            t.id();
            t.string("name");
            t.timestamps();
        });
        s.create("pg_users", |t| {
            t.id();
            t.big_integer("team_id");
            t.string("name");
            t.timestamp("created_at").nullable();
        });
        for sql in s.statements() {
            db.execute_script(sql).await.unwrap();
        }
        db.table("pg_teams").insert(&json!({ "name": "Drums", "created_at": "2020-01-01T00:00:00Z" })).await.unwrap();
        let users: Vec<_> = (0..200)
            .map(|i| json!({ "team_id": 1, "name": format!("n{}", i % 3), "created_at": format!("2026-01-01T00:00:0{}Z", i % 2) }))
            .collect();
        db.table("pg_users").insert_many(&users).await.unwrap();
    }
    all
}

#[chyabrung::test]
async fn every_row_is_on_one_page() {
    let _one = ONE.lock().await;
    for db in databases().await {
        for query in [User::on(&db), User::on(&db).latest(), User::on(&db).order_by("name"), User::on(&db).order_by_raw("name DESC")] {
            let mut seen = BTreeSet::new();
            let mut page = 1;
            loop {
                let found = query.paginate(page, 7).await.unwrap();
                assert_eq!((found.total, found.last_page), (200, 29));
                for user in &found.data {
                    assert!(seen.insert(user.id), "{:?}: {} is on two pages of {query:?}", db.dialect(), user.id);
                }
                if !found.has_more() {
                    break;
                }
                page += 1;
            }
            assert_eq!(seen.len(), 200, "{:?}: {query:?}", db.dialect());
        }
        // The newest first, also among those of the same second.
        let ids: Vec<i64> = User::on(&db).latest().paginate(1, 3).await.unwrap().data.iter().map(|u| u.id).collect();
        assert!(ids.is_sorted_by(|a, b| a > b), "{ids:?}");
        let ids: Vec<i64> = User::on(&db).order_by_desc("id").paginate(1, 2).await.unwrap().data.iter().map(|u| u.id).collect();
        assert!(ids.is_sorted_by(|a, b| a > b), "{ids:?}");

        for far in [30, u64::MAX] {
            let found = User::on(&db).latest().paginate(far, 7).await.unwrap();
            assert_eq!((found.data.len(), found.current_page, found.last_page), (0, far, 29));
        }
        // Only what is selected can be ordered by.
        let names = db.table("pg_users").select(&["name"]).distinct().order_by("name").paginate::<String>(2, 2).await.unwrap();
        assert_eq!((names.data, names.total), (vec!["n2".to_string()], 3));
        let groups = User::on(&db).select(&["name"]).group_by("name").builder().order_by("name").paginate::<String>(1, 5).await.unwrap();
        assert_eq!(groups.total, 3);
    }
}

#[chyabrung::test]
async fn joined_models() {
    let _one = ONE.lock().await;
    for db in databases().await {
        let on = db.dialect();
        let joined = || User::on(&db).join("pg_teams", "pg_teams.id", "=", "pg_users.team_id").where_("pg_teams.name", "Drums");
        let all = joined().where_("name", "n1").latest().get().await.unwrap();
        assert!(all.len() == 67 && all.iter().all(|u| u.name == "n1"), "{on:?}");
        let page = joined().distinct().latest().paginate(2, 150).await.unwrap();
        assert_eq!((page.data.len(), page.total), (50, 200), "{on:?}");
        assert_eq!(joined().first().await.unwrap().unwrap().team_id, 1);

        let rows = db.table("pg_users").join("pg_teams", "pg_teams.id", "=", "pg_users.team_id").distinct();
        let named = rows.clone().select(&["pg_users.id", "pg_teams.id"]).order_by("pg_users.id").paginate::<JsonValue>(1, 5).await.unwrap();
        assert_eq!((named.data.len(), named.total), (5, 200), "{on:?}");
        let any = rows.paginate::<JsonValue>(1, 5).await;
        match on {
            Dialect::MySql => assert!(any.unwrap_err().message().contains("two columns have the same name")),
            _ => assert_eq!(any.unwrap().total, 200),
        }
    }
}

#[chyabrung::test]
async fn limits_and_locks() {
    let _one = ONE.lock().await;
    for db in databases().await {
        let on = db.dialect();
        for wrong in [User::on(&db).limit(5).paginate(1, 20).await.map(|_| ()), db.table("pg_users").offset(5).paginate::<User>(1, 20).await.map(|_| ())] {
            assert!(wrong.unwrap_err().message().contains("chooses the limit and offset itself"));
        }
        assert_eq!(User::on(&db).limit(u64::MAX).offset(u64::MAX).get().await.unwrap().len(), 0, "{on:?}");
        assert_eq!(User::on(&db).limit(u64::MAX).get().await.unwrap().len(), 200, "{on:?}");

        assert_eq!(User::on(&db).lock_for_update().paginate(1, 5).await.unwrap().data.len(), 5);
        let names = db.table("pg_users").select(&["name"]).distinct().lock_for_update();
        assert_eq!(names.count().await.unwrap(), 3, "{on:?}");
        match (on, names.paginate::<String>(1, 5).await) {
            (Dialect::Postgres, found) => assert!(found.unwrap_err().message().contains("PostgreSQL can't lock")),
            (_, found) => assert_eq!(found.unwrap().total, 3),
        }
    }
}

#[chyabrung::test]
async fn page_links_stay_on_the_site() {
    let dir = tempfile::tempdir().unwrap();
    let links = r#"{% set here = [posts.current_page, posts.last_page]|min %}
        {%- if posts.current_page > 1 %}<a href="{{ page_url([posts.current_page - 1, posts.last_page]|min) }}">back</a>{% endif %}
        {%- for number in range([here - 2, 1]|max, [here + 2, posts.last_page]|min + 1) %}[{{ number }}]{% endfor %}"#;
    std::fs::write(dir.path().join("list.chy.rs"), links).unwrap();
    std::fs::write(dir.path().join("here.chy.rs"), "<a href=\"{{ page_url(2) }}\">{{ path }}</a>").unwrap();
    let c = TestClient::new(App::bare().views(Views::new(dir.path())).routes(|route: &mut Route| {
        route.get("/list/{page}", |Path(page): Path<u64>| async move {
            view("list", data! { posts: json!({ "current_page": page, "last_page": 200_000 }) })
        });
        route.view("/{*rest}", "here");
    }));
    c.get("//evil.example/x?q=a").html().send().await.assert_see("<a href=\"/evil.example/x?q=a&amp;page=2\">/evil.example/x</a>");
    c.get("/list/1").html().send().await.assert_see("[1][2][3]").assert_dont_see("[4]").assert_dont_see("back");
    c.get("/list/50").html().send().await.assert_see("page=49").assert_see("[48][49][50][51][52]").assert_dont_see("[53]");
    for far in ["200001", "18446744073709551615"] {
        c.get(&format!("/list/{far}")).html().send().await.assert_ok().assert_see("page=200000\"").assert_see("[199998][199999][200000]");
    }
}
