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
    // What the client did wrong is not a failure of the server, and the file
    // from before stays.
    let send = |chunks: Vec<std::io::Result<&'static str>>| {
        let chunks = chunks.into_iter().map(|c| c.map(chyabrung::bytes::Bytes::from));
        let body = chyabrung::Body::from_stream(chyabrung::futures_util::stream::iter(chunks));
        c.service().call(chyabrung::http::Request::put(&to).body(body).unwrap())
    };
    assert_eq!(send(vec![Ok("new"), Ok("too large")]).await.status(), 413, "its length is not known before");
    assert_eq!(send(vec![Ok("new"), Err(std::io::Error::other("connection lost"))]).await.status(), 400);
    let url = c.get("/watch").send().await.assert_ok().text();
    c.get(&url).send().await.assert_ok().assert_see("0123456789");
    let part = c.get(&url).header("range", "bytes=3-5").send().await.assert_status(206).assert_header("content-range", "bytes 3-5/10");
    assert_eq!(part.text(), "345");
}

#[chyabrung::test]
async fn a_disk_and_static_files_cannot_share_an_address() {
    let app = App::bare().storage(Filesystems::from_env()).static_files("/storage", "storage/app/public");
    let error = app.into_service().err().unwrap();
    assert!(error.message().contains("Remove the `.static_files` line"), "{}", error.message());
}

#[chyabrung::test]
async fn files_from_handlers_have_parts_and_versions() {
    let disk = storage::fake("local").unwrap();
    disk.put("v.txt", "0123456789").await.unwrap();
    let c = TestClient::new(App::bare().routes(|route| {
        route.get("/watch", || async { storage::response("v.txt") });
        route.get("/mine", |req: Request| async move { storage::response(&format!("{}.txt", req.header("x-user").unwrap_or_default())) });
    }));
    let all = c.get("/watch").send().await.assert_ok().assert_header("accept-ranges", "bytes").assert_see("0123456789");
    let part = c.get("/watch").header("range", "bytes=3-5").send().await.assert_status(206).assert_header("content-range", "bytes 3-5/10");
    assert_eq!((part.text().as_str(), part.header("content-length")), ("345", Some("3")));
    c.get("/watch").header("range", "bytes=10-").send().await.assert_status(416).assert_header("content-range", "bytes */10");
    let since = all.header("last-modified").unwrap();
    c.get("/watch").header("range", "bytes=3-5").header("if-range", since).send().await.assert_status(206);
    c.get("/watch").header("range", "bytes=3-5").header("if-range", "Thu, 01 Jan 1970 00:00:00 GMT").send().await.assert_ok();
    c.get("/watch").header("if-none-match", all.header("etag").unwrap()).send().await.assert_status(304);
    // One address can give each visitor another file: the version tells them apart.
    for (name, text) in [("ann.txt", "for ann"), ("bob.txt", "for bob")] {
        disk.put(name, text).await.unwrap();
        let file = std::fs::File::options().write(true).open(disk.path(name).unwrap().unwrap()).unwrap();
        file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000)).unwrap();
    }
    let ann = c.get("/mine").header("x-user", "ann").send().await.assert_see("for ann");
    c.get("/mine").header("x-user", "ann").header("if-none-match", ann.header("etag").unwrap()).send().await.assert_status(304);
    c.get("/mine").header("x-user", "bob").header("if-none-match", ann.header("etag").unwrap()).send().await.assert_ok().assert_see("for bob");
    disk.put("v.txt", "changed").await.unwrap();
    c.get("/watch").header("if-none-match", all.header("etag").unwrap()).send().await.assert_ok().assert_see("changed");
}

/// The example of `docs/images.md`.
mod photos {
    use super::*;

    #[model]
    pub struct Photo {
        pub id: i64,
        pub title: String,
        pub path: String,
    }

    #[derive(Deserialize, Validate)]
    struct NewPhoto {
        #[validate(required, max = 200)]
        title: String,
        #[validate(required, image, max_kilobytes = 4096)]
        image: UploadedFile,
    }

    #[derive(Deserialize, Validate)]
    struct EditPhoto {
        #[validate(required, max = 200)]
        title: String,
        #[validate(image, max_kilobytes = 4096)]
        image: Option<UploadedFile>,
    }

    #[derive(Deserialize, Validate)]
    struct NewAlbum {
        #[validate(required, image, max = 10, max_kilobytes = 4096)]
        images: Vec<UploadedFile>,
    }

    struct PhotoController;

    #[controller]
    impl PhotoController {
        async fn index() -> Result<View> {
            let photos = Photo::query().order_by_desc("id").paginate(1, 24).await?;
            Ok(view("photos.index", data! { photos }))
        }

        async fn store(input: NewPhoto) -> Result<Redirect> {
            let path = input.image.store("photos").disk("public").await?;
            Photo::create(&json!({ "title": input.title, "path": path })).await?;
            Ok(Redirect::to("/photos"))
        }

        async fn update(mut photo: Photo, input: EditPhoto) -> Result<Redirect> {
            let mut old = None;
            if let Some(image) = &input.image {
                let path = image.store("photos").disk("public").await?;
                old = Some(std::mem::replace(&mut photo.path, path));
            }
            photo.title = input.title;
            photo.save().await?;
            if let Some(old) = old {
                storage::disk("public")?.delete(&old).await?;
            }
            Ok(Redirect::to("/photos"))
        }

        async fn destroy(photo: Photo) -> Result<Redirect> {
            photo.delete().await?;
            storage::disk("public")?.delete(&photo.path).await?;
            Ok(Redirect::to("/photos"))
        }

        async fn album(input: NewAlbum) -> Result<Redirect> {
            for image in &input.images {
                let path = image.store("photos").disk("public").await?;
                Photo::create(&json!({ "title": "Untitled", "path": path })).await?;
            }
            Ok(Redirect::to("/photos"))
        }
    }

    async fn clean_up() -> Result<()> {
        let disk = storage::disk("public")?;
        let files: Vec<String> = disk.files("photos")?.try_collect().await?;
        for path in files {
            let old = disk.last_modified(&path).await? < now().minus(1.day());
            if old && Photo::query().where_("path", &path).count().await? == 0 {
                disk.delete(&path).await?;
            }
        }
        Ok(())
    }

    fn picture(width: u32, height: u32) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        image::RgbImage::new(width, height).write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[chyabrung::test]
    async fn upload_show_change_and_delete() {
        let dir = tempfile::tempdir().unwrap();
        let public = dir.path().join("public");
        std::fs::create_dir_all(dir.path().join("views/photos")).unwrap();
        std::fs::create_dir_all(&public).unwrap();
        std::fs::write(
            dir.path().join("views/photos/index.chy.rs"),
            r#"{% for photo in photos.data %}{{ image("/storage/" ~ photo.path, alt=photo.title, width=400) }}{% endfor %}"#,
        )
        .unwrap();
        let db = chyabrung_testing::test_db().await;
        db.execute("CREATE TABLE photos (id INTEGER PRIMARY KEY AUTOINCREMENT, title TEXT NOT NULL, path TEXT NOT NULL)", Vec::<Value>::new()).await.unwrap();
        let disks = Filesystems::from_env().add_disk("public", LocalDisk::new(&public).mount("/storage").public());
        let app = App::bare()
            .state(db.clone())
            .storage(disks)
            .views(Views::new(dir.path().join("views")))
            .body_limit(20 * 1024 * 1024)
            .routes(|route| {
                route.get("/photos", PhotoController::index);
                route.post("/photos", PhotoController::store);
                route.post("/photos/album", PhotoController::album);
                route.post("/photos/{photo}", PhotoController::update);
                route.post("/photos/{photo}/delete", PhotoController::destroy);
                route.post("/clean", || async { clean_up().await.map(|()| "ok") });
            });
        let c = TestClient::new(app);
        let stored = || std::fs::read_dir(public.join("photos")).unwrap().count();
        let path = |id: i64| {
            let db = db.clone();
            async move { Photo::on(&db).find(id).await.unwrap().path }
        };

        c.post("/photos").field("title", "Cat").attach("image", TestFile::new("cat.png", "no picture")).send().await.assert_invalid("image");
        c.post("/photos").field("title", "Cat").attach("image", TestFile::new("cat.png", picture(1000, 500))).send().await.assert_redirect("/photos");
        let first = path(1).await;
        c.get("/photos").html().send().await.assert_ok()
            .assert_see(&format!("/_chy/image/640/storage/{first}?v=")).assert_see("height=\"200\"").assert_see("alt=\"Cat\"");
        c.get(&format!("/storage/{first}")).send().await.assert_ok().assert_header("content-type", "image/png");
        let small = c.get(&format!("/_chy/image/320/storage/{first}")).send().await.assert_ok();
        assert_eq!(image::load_from_memory(&small.body).unwrap().height(), 160);

        // An address with the version can be kept, one without is asked for again.
        assert_eq!(small.header("cache-control"), Some("no-cache"));
        let page = c.get("/photos").html().send().await.text();
        let address = page.split("srcset=\"").nth(1).unwrap().split(' ').next().unwrap().to_string();
        c.get(&address).send().await.assert_ok().assert_header("cache-control", "public, max-age=31536000, immutable");
        c.get(&format!("{address}0")).send().await.assert_ok().assert_header("cache-control", "no-cache");

        // A file that only starts like a picture must not take the page down.
        c.post("/photos").field("title", "Bad").attach("image", TestFile::new("a.png", b"\x89PNG\r\n\x1a\n".to_vec())).send().await.assert_invalid("image");
        let bad = public.join("photos/bad.png");
        std::fs::write(&bad, b"\x89PNG\r\n\x1a\n and then something else").unwrap();
        db.execute("INSERT INTO photos (id, title, path) VALUES (99, 'Bad', 'photos/bad.png')", Vec::<Value>::new()).await.unwrap();
        c.get("/photos").html().send().await.assert_ok().assert_see("src=\"/storage/photos/bad.png").assert_see("alt=\"Cat\"");
        db.execute("DELETE FROM photos WHERE id = 99", Vec::<Value>::new()).await.unwrap();
        std::fs::remove_file(&bad).unwrap();

        // A picture that is small already is sent as the file it is.
        std::fs::write(public.join("tiny.png"), picture(20, 10)).unwrap();
        let tiny = c.get("/_chy/image/320/storage/tiny.png").send().await.assert_ok().assert_header("content-type", "image/png").assert_header("cache-control", "no-cache");
        assert_eq!(tiny.body[..], picture(20, 10)[..]);
        assert!(tiny.header("accept-ranges").is_some(), "served like a file, in pieces");

        c.post("/photos/1").field("title", "Same cat").send().await.assert_redirect("/photos");
        assert_eq!(path(1).await, first);
        c.post("/photos/1").field("title", "Dog").attach("image", TestFile::new("dog.png", picture(10, 10))).send().await.assert_redirect("/photos");
        assert!(path(1).await != first && stored() == 1);
        c.get(&format!("/storage/{first}")).send().await.assert_not_found();

        let two = || TestFile::new("a.png", picture(5, 5));
        c.post("/photos/album").attach("images", two()).attach("images", two()).send().await.assert_redirect("/photos");
        assert_eq!(stored(), 3);
        c.post("/photos/1/delete").send().await.assert_redirect("/photos");
        assert_eq!(stored(), 2);
        c.post("/photos/1/delete").send().await.assert_not_found();

        std::fs::write(public.join("photos/lost.png"), "x").unwrap();
        c.post("/clean").send().await.assert_ok();
        assert_eq!(stored(), 3);
        travel(2.days());
        c.post("/clean").send().await.assert_ok();
        assert_eq!(stored(), 2);
    }
}
