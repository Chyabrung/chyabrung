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
        .assert_see("$12.50<!--/chy:content--><!--chy:end--><script defer src=\"/_chy/app.js");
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

#[chyabrung::test]
async fn toasts_theme_and_page_urls() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        &[
            ("home.chy.rs", "<html data-theme=\"{{ theme }}\"><body>{{ page_url(3) }}</body></html>"),
            ("part.chy.rs", "<p>part</p>"),
        ],
    );
    let c = TestClient::new(App::bare().middleware(sessions(Key::generate())).views(Views::new(dir.path())).routes(|route| {
        route.view("/", "home");
        route.view("/part", "part");
        route.get("/save", |session: Session| async move {
            session.toast("Saved <1>")?;
            session.toast_error("Not sent")?;
            Ok::<_, Error>(Redirect::to("/"))
        });
    }));
    c.get("/save").send().await.assert_redirect("/");
    c.get("/?q=a%26b&page=2")
        .html()
        .send()
        .await
        .assert_see("<div data-toast=\"success\" role=\"status\">Saved &lt;1&gt;</div><div data-toast=\"error\" role=\"status\">Not sent</div><!--chy:end-->")
        .assert_see("/?q=a%26b&amp;page=3")
        .assert_see("data-theme=\"\"");
    c.get("/").html().send().await.assert_dont_see("data-toast");
    c.get("/").html().header("cookie", "chy_theme=dark").send().await.assert_see("data-theme=\"dark\"");
    c.get("/").html().header("cookie", "chy_theme=x\"y").send().await.assert_see("data-theme=\"\"");
}

#[chyabrung::test]
async fn offline_page_and_worker() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), &[("home.chy.rs", "<body>home</body>")]);
    let c = TestClient::new(App::bare().views(Views::new(dir.path())));
    c.get("/_chy/sw.js").send().await.assert_ok().assert_header("service-worker-allowed", "/").assert_dont_see("chy-VERSION");
    c.get("/_chy/offline").send().await.assert_ok().assert_see("You are offline");
    write(dir.path(), &[("offline.chy.rs", "<body>my own page</body>")]);
    c.get("/_chy/offline").send().await.assert_ok().assert_see("my own page");
}

#[chyabrung::test]
async fn images_in_several_sizes() {
    let dir = tempfile::tempdir().unwrap();
    let public = dir.path().join("public");
    std::fs::create_dir_all(&public).unwrap();
    image::RgbImage::from_pixel(1000, 500, image::Rgb([200, 30, 30])).save(public.join("red cat.jpg")).unwrap();
    std::fs::write(public.join("notes.txt"), "text").unwrap();
    std::fs::write(public.join("broken.png"), "not a picture").unwrap();
    write(
        dir.path(),
        &[
            ("cat.chy.rs", "{{ image(\"/assets/red cat.jpg\", alt=\"A \\\"cat\\\"\", width=400) }}"),
            ("silent.chy.rs", "{{ image(\"/assets/red cat.jpg\") }}"),
            ("lost.chy.rs", "{{ image(\"/assets/dog.jpg\", alt=\"\") }}"),
        ],
    );
    let c = TestClient::new(App::bare().static_files("/assets", &public).views(Views::new(dir.path())).routes(|route| {
        route.view("/cat", "cat");
        route.view("/silent", "silent");
        route.view("/lost", "lost");
    }));
    c.get("/cat")
        .send()
        .await
        .assert_ok()
        .assert_see("width=\"400\" height=\"200\"")
        .assert_see("/_chy/image/640/assets/red%20cat.jpg 640w")
        .assert_see("/assets/red%20cat.jpg 1000w")
        .assert_see("alt=\"A &quot;cat&quot;\"")
        .assert_dont_see("1280w");
    c.get("/silent").send().await.assert_status(500);
    c.get("/lost").send().await.assert_status(500);
    let res = c.get("/_chy/image/320/assets/red%20cat.jpg").send().await.assert_ok().assert_header("content-type", "image/jpeg");
    let small = image::load_from_memory(&res.body).unwrap();
    assert_eq!((small.width(), small.height()), (320, 160));
    for path in [
        "/_chy/image/321/assets/red%20cat.jpg",
        "/_chy/image/320/assets/notes.txt",
        "/_chy/image/320/assets/../cat.chy.rs",
        "/_chy/image/320/assets/%2e%2e/cat.chy.rs",
        "/_chy/image/320/other/red%20cat.jpg",
    ] {
        c.get(path).send().await.assert_not_found();
    }
    c.get("/_chy/image/320/assets/broken.png").send().await.assert_status(500);
}

#[chyabrung::test]
async fn later_parts_come_in_the_same_answer() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        &[
            ("home.chy.rs", "<body><i data-later=\"slow\">wait</i><i data-later=\"fast\">wait</i><i data-later=\"bad\">wait</i></body>"),
            ("part.chy.rs", "<b>{{ text }} {{ path }} {{ session(\"name\") }}</b>"),
        ],
    );
    let c = TestClient::new(App::bare().middleware(sessions(Key::generate())).views(Views::new(dir.path())).routes(|route| {
        route.get("/", |session: Session| async move {
            session.insert("name", "Ana")?;
            let part = |ms: u64, text: &'static str| async move {
                tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
                Ok(view("part", data! { text }))
            };
            Ok::<_, Error>(view("home", ()).later("slow", part(60, "slow")).later("fast", part(5, "fast")).later("bad", async { Err(Error::internal("secret")) }))
        });
    }));
    let res = c.get("/").html().header("accept-encoding", "gzip").send().await.assert_ok().assert_header("x-chy-later", "1");
    let html = res.text();
    let at = |text: &str| html.find(text).unwrap_or_else(|| panic!("no {text} in {html}"));
    assert!(at("<!--chy:end--><script src") < at("<!--chy:later-->"));
    assert!(at("<!--chy:later-->") < at("<template data-later=\"fast\"><b>fast / Ana</b></template><!--chy:next-->"));
    assert!(at("<b>fast") < at("<template data-later=\"slow\"><b>slow"));
    at("<template data-later=\"bad\" data-error>");
    assert!(html.ends_with("</body>"), "{html}");
}

#[chyabrung::test]
async fn tags_for_search_engines() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        &[
            ("layouts/app.chy.rs", "<head><title>{% block title %}{{ seo_title(\"Home\") }}{% endblock %}</title>{% block seo %}{{ seo() }}{% endblock %}</head><body>{% block content %}{% endblock %}</body>"),
            ("page.chy.rs", "{% extends \"layouts.app\" %}"),
            ("own.chy.rs", "{% extends \"layouts.app\" %}{% block seo %}{{ seo(description=\"Own\", canonical=\"/other\") }}{% endblock %}"),
            ("typo.chy.rs", "{{ seo(descripton=\"x\") }}"),
        ],
    );
    let c = TestClient::new(App::bare().views(Views::new(dir.path())).routes(|route| {
        let title = String::from("Shoes \"red\"");
        route.get("/shoes", move || {
            let title = title.clone();
            async move { view("page", ()).seo(&title, "Made\n by hand", "/assets/a.jpg") }
        });
        route.get("/hidden", || async { view("page", ()).noindex() });
        route.view("/own", "own");
        route.view("/typo", "typo");
        route.get("/robots.txt", seo::robots);
        route.get("/sitemap.xml", || async {
            let mut map = Sitemap::new();
            map.add("/").add("/a&b").add_changed("/café", "2024-05-01T10:00:00Z").add_changed("/never", None::<String>);
            map
        });
    }));
    let get = |path: &str| c.get(path).html().header("host", "shop.test").send();
    get("/shoes?page=2&ref=mail")
        .await
        .assert_ok()
        .assert_see("<title>Shoes &quot;red&quot;</title>")
        .assert_see("<meta name=\"description\" content=\"Made by hand\">")
        .assert_see("<meta property=\"og:title\" content=\"Shoes &quot;red&quot;\">")
        .assert_see("<meta property=\"og:image\" content=\"http://shop.test/assets/a.jpg\">")
        .assert_see("content=\"summary_large_image\"")
        .assert_see("<link rel=\"canonical\" href=\"http://shop.test/shoes?page=2\">");
    get("/hidden").await.assert_see("<title>Home</title>").assert_see("content=\"noindex\"").assert_dont_see("canonical").assert_dont_see("description");
    get("/own").await.assert_see("content=\"Own\"").assert_see("href=\"http://shop.test/other\"");
    get("/typo").await.assert_status(500);
    get("/robots.txt").await.assert_ok().assert_see("Disallow: /");
    get("/sitemap.xml")
        .await
        .assert_header("content-type", "application/xml; charset=utf-8")
        .assert_see("<loc>http://shop.test/a&amp;b</loc>")
        .assert_see("<loc>http://shop.test/caf%C3%A9</loc><lastmod>2024-05-01</lastmod>")
        .assert_see("<loc>http://shop.test/never</loc></url>");
}
