use chyabrung::prelude::*;
use chyabrung_testing::TestClient;
use std::path::Path as Dir;

fn write(dir: &Dir, files: &[(&str, &str)]) {
    for (name, html) in files {
        let file = dir.join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, html).unwrap();
    }
}

#[derive(Serialize)]
struct Post {
    id: i64,
    title: String,
    subtitle: Option<String>,
    created_at: String,
}

fn posts() -> Vec<Post> {
    vec![Post { id: 7, title: "<b>Hi</b>".into(), subtitle: None, created_at: "2024-05-01T10:00:00Z".into() }]
}

#[derive(Deserialize, Validate)]
struct NewPost {
    #[validate(required)]
    title: String,
    #[validate(required)]
    body: String,
}

async fn store(session: Session, input: NewPost) -> Result<Redirect> {
    session.flash("status", &format!("Saved {} {}", input.title, input.body.len()))?;
    Ok(Redirect::to("/new"))
}

fn client(dir: &Dir) -> TestClient {
    TestClient::new(
        App::bare()
            .middleware(sessions(Key::generate()))
            .middleware(csrf())
            .views(Views::new(dir).share("site", "My site").filter("money", |c: i64| format!("${}.{:02}", c / 100, c % 100)))
            .routes(|route| {
                route.get("/posts", || async {
                    let posts = posts();
                    view("posts.index", data! { posts, title: "Latest", price: 1250 })
                });
                route.get("/posts/{id}", |Path(id): Path<i64>| async move { id.to_string() }).name("posts.show");
                route.view("/new", "posts.new");
                route.post("/new", store);
                route.view("/part", "part");
                route.view("/typo", "typo");
                route.view("/missing", "nope.page");
                route.get("/login", |session: Session| async move {
                    session.login(&Identity { id: "5".into(), ..Default::default() })?;
                    Ok::<_, Error>(Redirect::to("/new"))
                });
                route.get("/teapot", || async { Err::<(), _>(Error::new(StatusCode::IM_A_TEAPOT, "Short and stout")) });
            }),
    )
}

const FILES: &[(&str, &str)] = &[
    (
        "layouts/app.chy.rs",
        "<!doctype html><html><head><title>{% block title %}{{ site }}{% endblock %}</title></head><body class=\"a\">{% include \"partials.nav\" %}{% block content %}{% endblock %}</body></html>",
    ),
    ("partials/nav.chy.rs", "<nav>{{ path }}{% if auth %} user {{ auth.id }}{% endif %}</nav>"),
    ("components.chy.rs", "{% macro card(title) %}<div class=\"card\">{{ title }}{{ caller() }}</div>{% endmacro %}"),
    (
        "posts/index.chy.rs",
        "{% extends \"layouts.app\" %}{% from \"components\" import card %}{% block title %}{{ title }}{% endblock %}
{% block content %}{% for post in posts %}{% call card(post.title) %}<a href=\"{{ route(\"posts.show\", id=post.id) }}\">{{ post.created_at|date }}[{{ post.subtitle }}]</a>{% endcall %}{% else %}none{% endfor %}{{ price|money }}{% endblock %}",
    ),
    (
        "posts/new.chy.rs",
        "{% extends \"layouts.app\" %}{% block content %}<p>{{ session(\"status\") }}</p><form>{{ csrf_field() }}<input name=\"title\" value=\"{{ old(\"title\", \"draft\") }}\"><i>{{ error(\"body\") }}</i></form>{% endblock %}",
    ),
    ("part.chy.rs", "<p>part</p>"),
    ("typo.chy.rs", "<h1>\n{{ titel }}\n</h1>"),
    ("errors/404.chy.rs", "<body>lost: {{ status }} {{ path }}</body>"),
    ("errors/error.chy.rs", "<body>{{ status }}: {{ message }}</body>"),
];

#[chyabrung::test]
async fn shows_data_layouts_and_components() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), FILES);
    let c = client(dir.path());
    c.get("/posts")
        .html()
        .send()
        .await
        .assert_ok()
        .assert_see("<title>Latest</title>")
        .assert_see("<body class=\"a\"><!--chy:body--><nav>/posts</nav>")
        .assert_see("<div class=\"card\">&lt;b&gt;Hi&lt;/b&gt;<a href=\"/posts/7\">01 May 2024[]</a></div>")
        .assert_see("$12.50<!--chy:end--><script defer src=\"/_chy/app.js");
    assert_eq!(c.get("/part").send().await.assert_ok().text(), "<p>part</p>");
    c.get("/_chy/app.js").send().await.assert_ok();
    write(dir.path(), &[("part.chy.rs", "<p>changed</p>")]);
    c.get("/part").send().await.assert_see("changed");
}

#[chyabrung::test]
async fn forms_show_errors_and_typed_values() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), FILES);
    let c = client(dir.path());
    c.get("/new").html().send().await.assert_see("value=\"draft\"").assert_see("name=\"_token\"").assert_see("<p></p>").assert_see("<i></i>");
    let post = |body: &'static str| {
        c.post("/new").html().csrf().header("host", "x.test").header("referer", "http://x.test/new").form(&[("title", "\"Mine\""), ("body", body)]).send()
    };
    post("").await.assert_redirect("/new");
    c.get("/new").html().send().await.assert_see("value=\"&quot;Mine&quot;\"").assert_see("The body field is required.").assert_see("data-failed");
    post("text").await.assert_redirect("/new");
    c.get("/new").html().send().await.assert_see("Saved").assert_see("value=\"draft\"");
    c.get("/login").html().send().await.assert_redirect("/new");
    c.get("/new").html().send().await.assert_see("<nav>/new user 5</nav>");
}

#[chyabrung::test]
async fn failures_say_what_to_do() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), FILES);
    let c = client(dir.path());
    c.get("/nowhere").html().send().await.assert_not_found().assert_see("lost: 404 /nowhere");
    c.get("/nowhere").send().await.assert_not_found().assert_dont_see("lost");
    c.get("/teapot").html().send().await.assert_status(418).assert_see("418: Short and stout");

    let views = Views::new(dir.path());
    let typo = views.render("typo", ()).unwrap_err().message().to_string();
    assert!(typo.contains("typo.chy.rs:2: a value used here was not given") && typo.contains("{{ titel }}"), "{typo}");
    let missing = views.render("nope.page", ()).unwrap_err().message().to_string();
    assert!(missing.contains("There is no view `nope.page`") && missing.contains("chy make:view nope.page"), "{missing}");
    for name in ["../secret", "a..b", "/etc/passwd", ""] {
        assert!(views.render(name, ()).unwrap_err().message().contains("not a view name"), "{name}");
    }
    write(dir.path(), &[("broken.chy.rs", "\n{% if %}")]);
    let broken = views.render("broken", ()).unwrap_err().message().to_string();
    assert!(broken.contains("broken.chy.rs:2:"), "{broken}");
    write(dir.path(), &[("quote.chy.rs", "<a title='{{ q }}'>{{ [1]|tojson }}</a>")]);
    assert_eq!(views.render("quote", data! { q: "'<" }).unwrap(), "<a title='&#39;&lt;'>[1]</a>");
}
