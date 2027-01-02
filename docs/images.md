# Images

Let people upload pictures, show them in the right size, and replace or delete them. This
page builds a small photo gallery that does all of it.

```sh
chy add storage     # saves the files
chy add images      # shows them in several sizes
```

In `src/lib.rs`, give the app its disks and allow bigger forms:

```rust
App::new()
    .storage(config::filesystems::filesystems())
    .body_limit(20 * 1024 * 1024)    // 20 MB for a whole form; 2 MB without this
```

## The model

The picture is a file on a disk. The database only keeps its path:

```rust
#[model]
pub struct Photo {
    pub id: i64,
    pub title: String,
    pub path: String,                   // "photos/3f2a….jpg"
}
```

```rust
schema.create("photos", |table| {
    table.id();
    table.string("title");
    table.string("path");
});
```

## Routes

```rust
route.get("/photos", PhotoController::index);
route.post("/photos", PhotoController::store);
route.post("/photos/{photo}", PhotoController::update);
route.post("/photos/{photo}/delete", PhotoController::destroy);
```

HTML forms can only send `GET` and `POST`, so changing and deleting use `POST` here. Put
these routes behind a [login](auth.md), and use a [policy](authorization.md) so people
only change their own pictures.

## Uploading

The form needs `enctype="multipart/form-data"`:

```html
<form method="post" action="/photos" enctype="multipart/form-data">
    {{ csrf_field() }}
    <input name="title" value="{{ old("title") }}">
    <p>{{ error("title") }}</p>
    <input type="file" name="image" accept="image/*">
    <p>{{ error("image") }}</p>
    <button>Upload</button>
</form>
```

```rust
#[derive(Deserialize, Validate)]
struct NewPhoto {
    #[validate(required, max = 200)]
    title: String,
    #[validate(required, image, max_kilobytes = 4096)]
    image: UploadedFile,
}

async fn store(input: NewPhoto) -> Result<Redirect> {
    let path = input.image.store("photos").disk("public").await?;
    Photo::create(&json!({ "title": input.title, "path": path })).await?;
    Ok(Redirect::to("/photos"))
}
```

`store` gives the file a random name, so two people can both upload `cat.jpg`.

### Checking the picture

| Rule | The file must |
|---|---|
| `image` | be a JPEG, PNG, GIF, WebP, AVIF or BMP image |
| `extensions = "jpg, png"` | be one of these kinds |
| `max_kilobytes = 4096` | be at most 4 MB |
| `dimensions(min_width = 200, ratio = "1/1")` | have this size in pixels |

The rules look at the contents of the file, not at its name. They read the start of it, so a
damaged picture can still get through; it then shows as a broken picture on the page. SVG files are not accepted
by `image`, because they can hold scripts. All rules are in
[Validation](validation.md#files).

### Several at once

```html
<input type="file" name="images" accept="image/*" multiple>
```

```rust
#[derive(Deserialize, Validate)]
struct NewAlbum {
    #[validate(required, image, max = 10, max_kilobytes = 4096)]
    images: Vec<UploadedFile>,          // at most 10 files of 4 MB
}

async fn album(input: NewAlbum) -> Result<Redirect> {
    for image in &input.images {
        let path = image.store("photos").disk("public").await?;
        Photo::create(&json!({ "title": "Untitled", "path": path })).await?;
    }
    Ok(Redirect::to("/photos"))
}
```

All files together must fit in `body_limit`; a bigger form gets a `413` answer.

## Showing

```rust
async fn index() -> Result<View> {
    let photos = Photo::query().order_by_desc("id").paginate(1, 24).await?;
    Ok(view("photos.index", data! { photos }))
}
```

```html
{% for photo in photos.data %}
    {{ image("/storage/" ~ photo.path, alt=photo.title, width=400) }}
{% endfor %}
```

`image` makes phones load a small file and large screens a sharp one. Pictures load when
they come into view, and the page does not jump.

| Option | Does |
|---|---|
| `alt="A cat"` | says what is in the picture, for people who cannot see it. Needed; `alt=""` for decoration |
| `width=400` | the width it is shown at, in pixels |
| `class="rounded"` | adds a CSS class |
| `sizes="50vw"` | says how much of the screen it fills |
| `eager=true` | loads it at once; for the picture at the top of the page |

- JPEG, PNG and WebP get smaller versions. Other kinds are shown as they are, and so are
  moving pictures, very large ones (over about 50 megapixels) and those that would not get
  smaller.
- It works for files on the `public` disk, on your own disks with `.public()`, and in
  folders served with `.static_files(…)`.
- The smaller files are made the first time someone needs them, and kept in
  `storage/cache/images`. Deleting or replacing a picture through its disk deletes them too.
  You can empty that folder at any time.
- You can save a new picture under the same name: its address changes, so browsers load it.
- The page fails when the file is missing, so change the database and the files together,
  as below.

It works for your own pictures too: `image("/assets/logo.png", alt="Acme")` is the file
`public/logo.png`.

## Replacing

The picture is optional in the edit form, so people can change only the title:

```rust
#[derive(Deserialize, Validate)]
struct EditPhoto {
    #[validate(required, max = 200)]
    title: String,
    #[validate(image, max_kilobytes = 4096)]
    image: Option<UploadedFile>,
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
```

The order matters: save the new file, then the database, and delete the old file last. If
something fails on the way, the old picture is still there.

## Deleting

```html
<form method="post" action="/photos/{{ photo.id }}/delete">
    {{ csrf_field() }}
    <button>Delete</button>
</form>
```

```rust
async fn destroy(photo: Photo) -> Result<Redirect> {
    photo.delete().await?;
    storage::disk("public")?.delete(&photo.path).await?;
    Ok(Redirect::to("/photos"))
}
```

Deleting a file that is already gone is not an error.

## Managing

```rust
let disk = storage::disk("public")?;

disk.exists(&photo.path).await?;                        // is it there?
disk.size(&photo.path).await?;                          // in bytes
disk.copy(&photo.path, "photos/copy.jpg").await?;
disk.move_to(&photo.path, "archive/1.jpg").await?;      // then save the new path
```

### Cleaning up

When the app stops halfway, a file can stay behind that no photo uses. Delete those every
night with the [schedule](scheduling.md):

```rust
use chyabrung::stream::TryStreamExt;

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
```

```rust
schedule.call(clean_up).daily();
```

It leaves files of the last day alone, because one may belong to an upload that is still
going on. Use a folder of its own for each model, so it never deletes the pictures of
another one.

## Private pictures

Everyone can open a file on the `public` disk. For a picture that only some people may
see, leave out `.disk("public")` and send it from a handler:

```rust
use chyabrung::storage::FileResponse;

async fn show(user: Auth<User>, photo: Photo) -> Result<FileResponse> {
    user.authorize(PhotoPolicy::view, &photo).await?;
    storage::response(&photo.path)
}

route.get("/photos/{photo}", PhotoController::show);
```

```html
<img src="/photos/{{ photo.id }}" alt="{{ photo.title }}">
```

Photos from a phone can hold the place where they were taken. The saved file is exactly
what was uploaded, so tell people before you make their photos public.

## Pictures in the cloud

To keep them on [S3 or Cloudflare R2](storage.md#s3-and-compatible-services), use
`.disk("s3")` everywhere. `image` only resizes files on your own server, so show these
with their URL:

```rust
let url = storage::disk("s3")?.url(&photo.path).await?;
```

```html
<img src="{{ url }}" alt="{{ photo.title }}" loading="lazy">
```

## Testing

`storage::fake` gives the test an empty disk of its own, and `TestFile::image` is a tiny
picture:

```rust
use chyabrung_testing::{test_db_with, TestClient, TestFile};

#[chyabrung::test]
async fn people_can_upload_a_photo() {
    let disk = storage::fake("public").unwrap();
    let db = test_db_with(&my_app::migrator()).await;
    let c = TestClient::new(my_app::app(db.clone()));

    c.post("/photos")
        .field("title", "Cat")
        .attach("image", TestFile::image("cat.png"))
        .send()
        .await
        .assert_redirect("/photos");

    let photo = Photo::on(&db).find(1).await.unwrap();
    disk.assert_exists(&photo.path).await;
}
```

`TestFile::new("cat.png", "no picture")` tests that something else is refused, with
`.assert_invalid("image")`.
