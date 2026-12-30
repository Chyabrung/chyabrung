//! `chyabrung::storage` as an app uses it.

use chyabrung::openapi::OpenApi;
use chyabrung::prelude::*;
use chyabrung::storage::{Filesystems, LocalDisk};
use chyabrung_testing::{travel, TestClient, TestFile};

#[derive(Debug, Deserialize, Validate)]
struct UpdateAvatar {
    #[validate(required, min = 2)]
    title: String,
    #[validate(required, image, max_kilobytes = 1)]
    avatar: UploadedFile,
    #[validate(extensions = "pdf, .TXT", message = "PDF or text, please.")]
    #[serde(default)]
    papers: Vec<UploadedFile>,
    #[validate(min_kilobytes = 1)]
    raw: Option<UploadedFile>,
}

struct AvatarController;

#[controller]
impl AvatarController {
    async fn store(form: UpdateAvatar) -> Result<String> {
        let _ = (&form.title, &form.papers, &form.raw);
        form.avatar.store("avatars").disk("public").await
    }
}

fn app() -> App {
    let disks = Filesystems::from_env()
        .add_disk("documents", LocalDisk::new("unused").mount("/documents"))
        .add_disk("images", LocalDisk::new("unused").mount("/images/").public());
    App::bare().storage(disks).routes(|route| {
        route.post("/avatar", AvatarController::store);
        route.get("/invoice", || async { storage::disk("documents")?.download("1.pdf") });
        route.get("/later", || async {
            chyabrung::task::spawn(async { storage::put("later.txt", "x").await }).await.unwrap()?;
            storage::disk("images")?.temporary_url("a.png", 5.minutes()).await
        });
    })
}

#[chyabrung::test]
async fn users_can_upload_an_avatar() {
    let disk = storage::fake("public").unwrap();
    let c = TestClient::new(app());
    let res = c.post("/avatar").field("title", "Me").attach("avatar", TestFile::image("me.html")).send().await.assert_ok();
    assert!(res.text().ends_with(".png"));
    disk.assert_exists(&res.text()).await;
    c.get(&disk.url(&res.text()).await.unwrap()).send().await.assert_ok().assert_header("content-type", "image/png");
}

#[chyabrung::test]
async fn files_are_validated() {
    let c = TestClient::new(app());
    let form = || c.post("/avatar").field("title", "Me");
    form().send().await.assert_invalid("avatar");
    form().attach("avatar", TestFile::new("a.png", "not an image")).send().await.assert_invalid("avatar");
    let mut big = b"\x89PNG\r\n\x1a\n".to_vec();
    big.resize(1025, 0);
    form().attach("avatar", TestFile::new("a.png", big)).send().await.assert_invalid("avatar");
    let ok = || form().attach("avatar", TestFile::image("a.png"));
    ok().attach("papers", TestFile::new("a.txt", "fine")).attach("papers", TestFile::image("b.txt")).send().await
        .assert_invalid("papers").assert_see("PDF or text, please.");
    ok().attach("raw", TestFile::new("a", "small")).send().await.assert_invalid("raw");
    c.post("/avatar").json(&json!({ "title": "Me", "avatar": "x" })).send().await.assert_status(422);
}

#[chyabrung::test]
async fn disks_of_the_app_are_served() {
    let documents = storage::fake("documents").unwrap();
    let images = storage::fake("images").unwrap();
    let local = storage::fake("local").unwrap();
    let c = TestClient::new(app());
    documents.put("1.pdf", "pdf").await.unwrap();
    images.put("a.png", "png").await.unwrap();

    c.get("/invoice").send().await.assert_ok().assert_header("content-disposition", "attachment; filename=\"1.pdf\"");
    c.get("/documents/1.pdf").send().await.assert_forbidden();
    c.get("/images/a.png").send().await.assert_ok().assert_see("png");
    let url = c.get("/later").send().await.assert_ok().text();
    local.assert_contents("later.txt", "x").await;
    c.get(&url).send().await.assert_ok();
    travel(6.minutes());
    c.get(&url).send().await.assert_forbidden();
}

#[test]
fn api_docs_show_the_file_field() {
    let spec = app().openapi_spec(&OpenApi::new("T", "1"));
    let body = &spec["paths"]["/avatar"]["post"]["requestBody"]["content"];
    assert!(body.get("multipart/form-data").is_some(), "{body}");
    assert_eq!(spec["components"]["schemas"]["UpdateAvatar"]["properties"]["avatar"]["format"], "binary");
}

#[chyabrung::test]
async fn uploads_have_a_size_limit_and_downloads_have_parts() {
    let dir = tempfile::tempdir().unwrap();
    let app = App::bare()
        .storage(Filesystems::from_env().add_disk("videos", LocalDisk::new(dir.path()).mount("/videos").max_upload(10)))
        .routes(|route| {
            route.get("/start", || async { Ok::<_, Error>(storage::disk("videos")?.temporary_upload_url("a.mp4", 5.minutes()).await?.url) });
            route.get("/watch", || async { storage::disk("videos")?.temporary_url("a.mp4", 5.minutes()).await });
        });
    let c = TestClient::new(app);
    let to = c.get("/start").send().await.assert_ok().text();
    c.put(&to).body("0123456789").send().await.assert_ok();
    c.put(&to).body("0123456789!").send().await.assert_status(413);
    let url = c.get("/watch").send().await.assert_ok().text();
    c.get(&url).send().await.assert_ok().assert_see("0123456789");
    let part = c.get(&url).header("range", "bytes=3-5").send().await.assert_status(206).assert_header("content-range", "bytes 3-5/10");
    assert_eq!(part.text(), "345");
}
