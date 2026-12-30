//! Texts in the visitor's language: views, handlers and validation messages.

use chyabrung::lang::Lang;
use chyabrung::prelude::*;
use chyabrung_testing::TestClient;

#[derive(Deserialize, Validate)]
struct Contact {
    #[validate(required)]
    email: String,
    #[validate(min = 3, message = "contact.short")]
    name: String,
    #[validate(max = 2)]
    code: String,
}

async fn language(Path(locale): Path<String>) -> Result<impl IntoResponse> {
    Ok((lang::remember(&locale)?, Redirect::to("/")))
}

fn write(dir: &std::path::Path, files: &[(&str, &str)]) {
    for (name, text) in files {
        let path = dir.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
}

fn client(dir: &std::path::Path) -> TestClient {
    write(
        dir,
        &[
            ("lang/en.toml", "welcome = \"Welcome, {name}!\"\nonly = \"English\"\n[cart]\nitems = { one = \"One item\", other = \"{count} items\" }\n[contact]\nshort = \"Too short\""),
            ("lang/ne.toml", "welcome = \"स्वागत छ, {name}!\"\n[contact]\nshort = \"धेरै छोटो\"\n[validation]\nrequired = \"{field} आवश्यक छ।\"\n[validation.fields]\nemail = \"इमेल\""),
            ("views/home.chy.rs", "<html lang=\"{{ locale }}\"><body>{{ t(\"welcome\", name=\"<b>\") }} {{ t(\"cart.items\", count=2) }} {{ t(\"only\") }} {{ t(\"no.such\") }}</body></html>"),
        ],
    );
    let app = App::bare().lang(Lang::new(dir.join("lang")).locale("en")).views(Views::new(dir.join("views"))).routes(|route| {
        route.get("/", || async { view("home", ()) });
        route.get("/text", || async { t!("welcome", name = "Ann") });
        route.get("/set/{to}", |Path(to): Path<String>| async move {
            lang::set_locale(&to)?;
            Ok::<_, Error>(Json(json!({ "text": t!("welcome", name = 1), "locale": lang::locale() })))
        });
        route.get("/other", || async { lang::with_locale("ne", async { t!("welcome", name = "x") }).await + &lang::locale() });
        route.get("/language/{locale}", language);
        route.post("/contact", |i: Contact| async move { i.email + &i.name + &i.code });
    });
    TestClient::new(app)
}

#[chyabrung::test]
async fn pages_and_messages_are_translated() {
    let dir = tempfile::tempdir().unwrap();
    let c = client(dir.path());
    let get = |url: &str, accept: &str| c.get(url).header("accept-language", accept).send();

    let en = get("/", "fr").await.assert_see("lang=\"en\"").assert_see("Welcome, &lt;b&gt;!").assert_see("2 items English no.such");
    assert_eq!(en.header("content-language"), Some("en"));
    assert!(en.header("vary").unwrap().contains("Accept-Language"));
    get("/", "ne-NP, en;q=0.4").await.assert_see("lang=\"ne\"").assert_see("स्वागत छ").assert_see("English");
    get("/text", "ne").await.assert_see("स्वागत छ, Ann!");
    let set = get("/set/ne", "en").await.assert_see("स्वागत छ, 1!").assert_json_path("locale", "ne");
    assert_eq!(set.header("content-language"), Some("ne"));
    get("/set/xx", "en").await.assert_status(404);
    get("/other", "en").await.assert_see("स्वागत छ, x!en");

    let body = json!({ "email": "", "name": "ab", "code": "abc" });
    let bad = c.post("/contact").header("accept-language", "ne").json(&body).send().await;
    bad.assert_see("इमेल आवश्यक छ।").assert_see("धेरै छोटो").assert_see("The code field may not be greater than 2 characters.");
    c.post("/contact").json(&body).send().await.assert_see("The email field is required.").assert_see("Too short");
    c.post("/contact").header("accept-language", "ne").json(&json!({ "name": "abc", "code": "" })).send().await.assert_see("इमेल आवश्यक छ।");

    get("/language/xx", "").await.assert_status(404);
    get("/language/ne", "").await.assert_status(303);
    get("/text", "en").await.assert_see("स्वागत छ, Ann!");
}

#[cfg(debug_assertions)]
#[chyabrung::test]
async fn edits_show_without_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let c = client(dir.path());
    c.get("/text").send().await.assert_see("Welcome, Ann!");
    write(dir.path(), &[("lang/de.toml", "welcome = \"Hallo, {name}\"")]);
    c.get("/text").header("accept-language", "de").send().await.assert_see("Hallo, Ann");
    write(dir.path(), &[("lang/fr.toml", "welcome = oops")]);
    c.get("/text").header("accept-language", "de").send().await.assert_see("Hallo, Ann");
}

#[test]
fn a_broken_file_stops_the_start() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), &[("en.toml", "a = 1")]);
    let e = App::bare().lang(Lang::new(dir.path())).into_service().unwrap_err();
    assert!(e.message().contains("en.toml"), "{}", e.message());
}
