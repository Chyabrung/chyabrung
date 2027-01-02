use chyabrung::prelude::*;
use chyabrung_testing::TestClient;
use std::path::Path as Dir;

#[live]
#[derive(Validate)]
pub struct Shop {
    #[validate(required, max = 10)]
    title: String,
    amount: i64,
    note: Option<i64>,
    items: Vec<String>,
    owner: i64,
}

#[live]
impl Shop {
    async fn mount(&mut self, Query(q): Query<Start>) -> Result<Option<Redirect>> {
        self.owner = 7;
        self.amount = q.amount.unwrap_or(1);
        Ok((self.amount == 99).then(|| Redirect::to("/closed")))
    }

    async fn add(&mut self) -> Result<()> {
        self.validate()?;
        self.items.push(std::mem::take(&mut self.title));
        Ok(())
    }

    async fn remove(&mut self, index: usize, who: Option<String>, session: Session) -> Result<()> {
        if index >= self.items.len() {
            return Err(Error::not_found("No such item"));
        }
        self.items.remove(index);
        session.insert("removed_by", &who.unwrap_or_default())
    }

    async fn leave(&self) -> Redirect {
        Redirect::temporary("/bye")
    }

    fn secret_helper(&self) -> usize {
        self.items.len()
    }

    async fn render(&self) -> View {
        view("shop", data! { count: self.secret_helper() })
    }
}

#[derive(Deserialize)]
struct Start {
    amount: Option<i64>,
}

#[live]
pub struct Broken;

#[live]
impl Broken {
    async fn save(&mut self) {}

    async fn render(&self, Path(name): Path<String>) -> View {
        view(&name, ())
    }
}

const SHOP: &str = r#"<html><head><title>Shop</title></head><body>
<form chy:submit="add"><input chy:model="title"><b>{{ error("title") }}</b></form>
<input chy:model.live='amount'><i>{{ error("amount") }}</i><input chy:model="note">
<p>{{ count }} items for {{ amount }}, note [{{ note }}], owner {{ owner }}</p>
{% for item in items %}<li>{{ item }}</li>{% endfor %}
<button chy:click="remove(0, 'me')">x</button>
</body></html>"#;

fn write(dir: &Dir, name: &str, html: &str) {
    std::fs::write(dir.join(format!("{name}.chy.rs")), html).unwrap();
}

fn client(dir: &Dir) -> TestClient {
    write(dir, "shop", SHOP);
    TestClient::new(App::bare().middleware(sessions(Key::generate())).middleware(csrf()).views(Views::new(dir)).routes(|route| {
        route.live("/shop", Shop).name("shop");
        route.live("/other", Shop);
        route.live("/private", Shop).middleware(require_auth());
        route.live("/broken/{name}", Broken);
        route.get("/login/{id}", |session: Session, Path(id): Path<String>| async move {
            session.login(&Identity { id, ..Default::default() })?;
            Ok::<_, Error>("in")
        });
        route.get("/plain", || async { view("plain", ()) });
    }))
}

#[chyabrung::test]
async fn fields_actions_and_messages() {
    let dir = tempfile::tempdir().unwrap();
    let c = client(dir.path());
    let page = c.live("/shop?amount=3").await.assert_see("0 items for 3, note [], owner 7");
    let page = page.call("add", ()).await.assert_see("<b>The title field is required.</b>").assert_see("0 items");
    let page = page.set("title", "<i>Tea</i>").call("add", ()).await.assert_see("<li>&lt;i&gt;Tea&lt;/i&gt;</li>").assert_see("1 items");
    let page = page.assert_dont_see("is required").set("amount", " 12 ").set("note", "4").refresh().await.assert_see("for 12, note [4]");
    let page = page.set("note", "").set("amount", "many").call("add", ()).await;
    let page = page.assert_see("<i>The amount field is not valid.</i>").assert_see("for 12, note []").assert_dont_see("title field is required");
    let page = page.call("remove", 5).await.assert_status(404);
    let page = page.call("remove", (0, "me")).await.assert_see("0 items");
    page.call("leave", ()).await.assert_status(303).assert_redirect("/bye");
    c.get("/shop?amount=99").html().send().await.assert_redirect("/closed");
}

#[chyabrung::test]
async fn the_browser_cannot_do_more_than_the_view_offers() {
    let dir = tempfile::tempdir().unwrap();
    let c = client(dir.path());
    let page = c.live("/shop").await;
    page.clone().set("owner", 1).refresh().await.assert_status(403);
    for hidden in ["secret_helper", "render", "mount", "nope"] {
        page.clone().call(hidden, ()).await.assert_status(400).assert_see("There is no action");
    }
    page.clone().call("remove", ()).await.assert_status(400);
    page.clone().call("remove", (0, "me", "more")).await.assert_status(400);

    let send = |path: &str, state: &str| c.post(path).csrf().header("x-chy-live", "1").json(&json!({ "state": state })).send();
    let state = page.state().to_string();
    assert!(!state.contains("owner"));
    send("/shop", &state).await.assert_ok();
    send("/other", &state).await.assert_status(419);
    let mut changed = state.clone().into_bytes();
    changed[40] = if changed[40] == b'A' { b'B' } else { b'A' };
    send("/shop", &String::from_utf8(changed).unwrap()).await.assert_status(419);
    c.post("/shop").header("x-chy-live", "1").json(&json!({ "state": state })).send().await.assert_status(419);
    c.post("/shop").csrf().json(&json!({ "state": state })).send().await.assert_status(400);
}

#[chyabrung::test]
async fn middleware_and_login_protect_actions() {
    let dir = tempfile::tempdir().unwrap();
    let c = client(dir.path());
    let send = |state: String| c.post("/private").csrf().header("x-chy-live", "1").json(&json!({ "state": state })).send();
    c.get("/shop").html().send().await.assert_ok();
    send("x".into()).await.assert_status(401);
    c.get("/login/1").send().await;
    c.get("/shop").html().send().await.assert_ok();
    let page = c.live("/private").await.refresh().await.assert_ok();
    let state = page.state().to_string();
    c.get("/login/2").send().await;
    c.get("/shop").html().send().await.assert_ok();
    send(state).await.assert_status(419);
}

#[chyabrung::test]
async fn mistakes_in_views_are_explained() {
    let dir = tempfile::tempdir().unwrap();
    let c = client(dir.path());
    for (html, message) in [
        ("<body><a chy:click=\"sav(1)\"></a></body>", "but Broken has no `async fn sav`. Its actions: `save`"),
        ("<body><input chy:model=\"name\"></body>", "needs a field `name`"),
        ("<body><a chy:clik=\"save\"></a></body>", "There is no `chy:clik`"),
        ("<p>part</p>", "needs a whole page"),
    ] {
        write(dir.path(), "page", html);
        let res = c.get("/broken/page").send().await.assert_status(500);
        assert!(res.json::<serde_json::Value>()["error"]["message"].as_str().unwrap().contains(message), "{}", res.text());
    }
    write(dir.path(), "plain", "<body><a chy:click=\"save\"></a></body>");
    c.get("/plain").send().await.assert_status(500).assert_see("works in live pages only");
    write(dir.path(), "plain", "<body><a chy:confirm=\"Sure?\"> chy:click=&quot;x&quot;</a></body>");
    c.get("/plain").send().await.assert_ok();
}

#[test]
fn routes_name_their_live_page() {
    let rows = App::bare().routes(|route| { route.live("/shop", Shop); }).route_table();
    assert!(rows.len() == 2 && rows.iter().all(|r| r.handler.as_deref() == Some("live:Shop")), "{rows:?}");
}
