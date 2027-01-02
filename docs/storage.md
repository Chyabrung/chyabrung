# File storage

Save and read files the same way whether they are on your machine or in the
cloud: Amazon S3, Cloudflare R2, DigitalOcean Spaces, Backblaze B2, MinIO.

Turn it on with `chy add storage`.

```rust
use chyabrung::prelude::*;

async fn report() -> Result<Redirect> {
    storage::put("reports/monthly.csv", "name,total\nAnn,42\n").await?;
    Ok(Redirect::to("/reports"))
}
```

`storage` comes with the prelude. Its functions work anywhere: handlers, jobs
and scripts.

## Disks

A disk is a place for files. There are three to start with:

| Disk | Files are in | Who can read them |
|---|---|---|
| `local` (default) | `storage/app/private` | your code, and people with a [temporary URL](#temporary-urls) |
| `public` | `storage/app/public` | everyone, at `/storage/...` |
| `s3` | the bucket in your `AWS_*` settings | as your bucket's policy says |

`storage::put(..)` and the other functions use the default disk, which
`FILESYSTEM_DISK` in `.env` names. Pick another one with `storage::disk`:

```rust
storage::disk("s3")?.put("reports/monthly.csv", report).await?;
```

Paths start from the disk's folder. A path that starts with `/` or contains
`..` is refused with a `storage::InvalidPath` error (`400`).

### Adding disks

List your disks in `src/config/filesystems.rs`:

```rust
use chyabrung::storage::{Filesystems, LocalDisk};

pub fn filesystems() -> Filesystems {
    Filesystems::from_env()
        .add_disk("documents", LocalDisk::new("storage/app/documents"))
}
```

Give them to the app in `src/lib.rs`. This also serves the files of disks
that have URLs, so it is needed for `/storage/...` to work:

```rust
App::new().storage(config::filesystems::filesystems())
```

And in `src/main.rs`, so that background jobs use them too:

```rust
config::filesystems::filesystems().install();
```

`chy add storage` creates `src/config/filesystems.rs`. A disk with a built-in name (`local`,
`public`, `s3`) replaces that one, and `.with_default("documents")` changes
the default.

### Local disks with URLs

A disk you add has no URLs until you give it a path with `mount`. People then
need a [temporary URL](#temporary-urls) for each file. Add `.public()` to let
everyone download the files:

```rust
Filesystems::from_env()
    .add_disk("images", LocalDisk::new("storage/app/images").mount("/images").public())
    .add_disk("documents", LocalDisk::new("storage/app/documents").mount("/documents"))
```

`banners/hero.png` on the `images` disk is now at `/images/banners/hero.png`.
A route of your own at the same path goes first. Don't serve the same path with
`.static_files(..)` too: the app then refuses to start.

Set `APP_URL=https://example.com` in `.env` to get full URLs from
`storage::url`; without it they start with `/`.

### S3 and compatible services

```dotenv
FILESYSTEM_DISK=s3
AWS_ACCESS_KEY_ID=your-key
AWS_SECRET_ACCESS_KEY=your-secret
AWS_DEFAULT_REGION=us-east-1
AWS_BUCKET=your-bucket
AWS_USE_PATH_STYLE_ENDPOINT=false
```

For a service other than Amazon, set its address too. Cloudflare R2:

```dotenv
AWS_DEFAULT_REGION=auto
AWS_ENDPOINT=https://<account>.r2.cloudflarestorage.com
AWS_USE_PATH_STYLE_ENDPOINT=true
```

| Setting | What it does |
|---|---|
| `AWS_URL` | the address in public URLs, like a CDN |
| `AWS_PREFIX` | keep every file under this folder of the bucket |
| `AWS_USE_PATH_STYLE_ENDPOINT` | `true` puts the bucket in the path instead of the host name; MinIO needs it |

Without a key and secret, they are looked up in `~/.aws/credentials`, then in
the role of the ECS task or EC2 machine.

More buckets:

```rust
use chyabrung::storage::S3Disk;

Filesystems::from_env()
    .add_disk("photos", S3Disk::r2("photos", "account-id").credentials(key, secret))
    .add_disk(
        "documents",
        S3Disk::new("acme-documents", "eu-west-1")
            .prefix("team")
            .credentials(key, secret)
            .endpoint("https://objects.example.com")
            .path_style()
            .public_url("https://documents.example.com"),
    )
```

| Method | What it does |
|---|---|
| `connect_timeout(5.seconds())` | the longest to wait for a connection (3.1 seconds by default) |
| `timeout(30.seconds())` | the longest one request may take, with the time to send the file (no limit by default) |
| `server_side_encryption("aws:kms")` | encrypt every file; `"AES256"` uses keys managed by S3 |
| `kms_key_id("alias/uploads")` | the KMS key to encrypt with |
| `bucket_key_enabled()` | make fewer requests to KMS, which lowers its cost |
| `storage_class("STANDARD_IA")` | a cheaper class for files you rarely read |

A request that fails because the service is busy or can't be reached is tried
up to three times.

For anything a disk has no method for, send your own signed request:

```rust
let uploads = storage::disk("uploads")?.s3_bucket()?;
let key = uploads.key("photos/hero.jpg")?;

uploads
    .put(&key)
    .header("x-amz-copy-source", format!("/{}/{key}", uploads.bucket))
    .header("x-amz-metadata-directive", "REPLACE")
    .header("cache-control", "max-age=31536000")
    .header("content-type", "image/jpeg")
    .send()
    .await?;
```

Such a request doesn't include the disk's encryption and storage class.

### Moving to another disk

A read-through disk lets you change disks while the app runs. New files go to
the first disk. Files are read from the first disk, and from the second when
they aren't there yet:

```rust
use chyabrung::storage::ReadThroughDisk;

Filesystems::from_env().add_disk("uploads", ReadThroughDisk::new("s3", "local"))
```

A file found on the second disk is copied to the first. If that copy fails, the
read still works and a warning is logged; `.throw_on_promotion_failure()`
makes it an error, and `.without_promotion()` turns copying off. Deleting a
file removes it from both disks.

When a file is saved while an old copy of it is on its way, the new one stays.
This works within one running app. If several servers share the disks and change
the same files, use `.without_promotion()`.

### A disk made on the spot

```rust
use chyabrung::storage::LocalDisk;

let imports = storage::build(LocalDisk::new("/var/imports"))?;
let orders = imports.get("orders.csv").await?;
```

A local disk made this way has no URLs.

## Reading files

```rust
let bytes = storage::get("reports/monthly.csv").await?;
let text = storage::get_string("reports/monthly.csv").await?;
let settings: Settings = storage::json("settings.json").await?;

if storage::exists("reports/monthly.csv").await? { ... }
if storage::missing("reports/monthly.csv").await? { ... }
```

These read the whole file into memory, so files over 8 MiB are refused with a
`storage::TooLarge` error. Raise the limit, or read the file in chunks:

```rust
let bytes = storage::get_with_limit("exports/orders.csv", 32 * 1024 * 1024).await?;

let mut file = storage::read_stream("exports/orders.csv").await?;
while let Some(chunk) = file.stream.try_next().await? {
    // a piece of the file
}
```

A missing file is a `storage::NotFound` error, which becomes a `500` response,
because a file your app expects should be there. When the name comes from the
visitor, make it a `404`:

```rust
use chyabrung::storage::NotFound;

async fn show(Path(name): Path<String>) -> Result<String> {
    match storage::get_string(&format!("reports/{name}")).await {
        Err(e) if e.is::<NotFound>() => Err(Error::not_found("No such report")),
        found => found,
    }
}
```

### Downloads

Return `storage::download` from a handler to have the browser save the file, or
`storage::response` to show it (a PDF, an image). Both give a `404` if the file
is missing:

```rust
use chyabrung::storage::FileResponse;

async fn invoice(user: Auth<User>, invoice: Invoice) -> Result<FileResponse> {
    user.authorize(InvoicePolicy::view, &invoice).await?;
    Ok(storage::download(&format!("invoices/{}.pdf", invoice.id))?.name("Invoice.pdf"))
}
```

Every download goes through your handler, so you decide who gets the file.
Videos can seek and downloads can resume, on S3 too. A browser that already has
the file only asks if it changed.

### Public URLs

```rust
let url = storage::disk("public")?.url("avatars/1.png").await?;   // /storage/avatars/1.png
```

This works on `public`, on your own disks with `.public()`, and on S3. A private
local disk returns an error.

### Temporary URLs

Give someone a private file for a while:

```rust
let url = storage::temporary_url("invoices/1.pdf", 5.minutes()).await?;

let url = storage::download("invoices/1.pdf")?
    .name("Invoice.pdf")
    .content_type("application/pdf")
    .temporary_url(5.minutes())
    .await?;
```

Local disks sign the URL with `APP_KEY`. On S3 it leads straight to the bucket
and can live for up to 7 days.

A browser can also upload straight to a disk. On S3 the file then doesn't pass
through your app, which is good for videos:

```rust
use chyabrung::storage::TemporaryUpload;

async fn start_upload(_user: Auth) -> Result<Json<TemporaryUpload>> {
    Ok(Json(storage::temporary_upload_url("incoming/video.mp4", 5.minutes()).await?))
}
```

```js
const upload = await (await fetch("/uploads", { method: "POST" })).json();
await fetch(upload.url, { method: upload.method, headers: upload.headers, body: file });
```

`temporary_upload_url_with_type(path, 5.minutes(), "video/mp4")` accepts only
uploads that say they are `video/mp4`. They may still hold something else, so
check the file before you use it. The URL works until it expires, also more than
once. `App::body_limit` does not apply to these uploads: a local disk takes
files up to 100 MiB, or what you set with `.max_upload(bytes)`. S3 has no such
limit for these URLs: it takes up to 5 GB. Only give them to people you trust,
and look at the `storage::size` of the file before you use it.

### Paths on your machine

Some programs need a real file. `path` tells where it is, or `None` when the
disk isn't local:

```rust
if let Some(path) = storage::disk("local")?.path("imports/orders.csv")? {
    // give `path` to the program
}
```

### Size, time and type

```rust
let bytes = storage::size("reports/monthly.csv").await?;
let changed = storage::last_modified("reports/monthly.csv").await?;
let mime = storage::mime_type("reports/monthly.csv").await?;

let file = storage::metadata("reports/monthly.csv").await?;   // .size, .last_modified, .content_type
```

The type comes from the file's name, not its contents. Don't use it for security.

## Writing files

`put` takes text or bytes and replaces any old file:

```rust
storage::put("reports/monthly.csv", "name,total\n").await?;
storage::put("avatars/1.png", bytes).await?;
```

`put` holds the file in memory. For large files, `write_stream` takes a stream
and stores the pieces as they come. If the stream breaks off, no half file is
left and the old one stays:

```rust
let file = storage::disk("local")?.read_stream("exports/orders.csv").await?;
storage::disk("s3")?.write_stream("exports/orders.csv", file.stream).await?;
```

A download from another service, with the [HTTP client](http-client.md):

```rust
let export = client::get("https://partner.example.com/orders.csv").stream().await?;
storage::write_stream("exports/orders.csv", export.chunks()).await?;
```

### Copying and moving

```rust
storage::copy("reports/annual.pdf", "archive/annual.pdf").await?;
storage::move_to("reports/annual.pdf", "archive/annual.pdf").await?;

let local = storage::disk("local")?;
let s3 = storage::disk("s3")?;
local.copy_to_disk(&s3, "reports/annual.pdf").await?;
local.move_to_disk_as(&s3, "reports/annual.pdf", "archive/annual.pdf").await?;
```

Moving to another disk deletes the original only after the copy is complete.
There are also `copy_to_disk_as` and `move_to_disk`.

### File uploads

Put an `UploadedFile` in an input type, and save it with `store`:

```rust
#[derive(Deserialize, Validate)]
struct UpdateAvatar {
    #[validate(required, image, max_kilobytes = 2048)]
    avatar: UploadedFile,
}

async fn update(_user: Auth, form: UpdateAvatar) -> Result<Redirect> {
    let path = form.avatar.store("avatars").disk("public").await?;
    // keep `path` in your database
    Ok(Redirect::to("/profile"))
}
```

```html
<form method="post" action="/avatar" enctype="multipart/form-data">
  <input type="file" name="avatar">
  <button>Save</button>
</form>
```

`store` makes up a random name with the extension that fits the file's
contents, and gives you the path. Without `.disk(..)` the default disk is used.
Choose the name yourself with `store_as`:

```rust
let extension = form.avatar.extension().unwrap_or("png");
form.avatar.store_as("avatars", format!("{}.{extension}", user.id)).disk("public").await?;
```

`extension()` looks at the contents, not at the name the visitor sent. Never
use `client_name()` as the file's name: visitors choose it and could replace
each other's files.

For replacing, deleting and showing pictures, see [Images](images.md).

The rules for files are in [Validation](validation.md#files). The whole form
must fit in `App::body_limit` (2 MiB unless you change it).

## Deleting files

```rust
storage::delete("avatars/1.png").await?;                         // fine if it isn't there
storage::delete_many(["reports/january.csv", "reports/february.csv"]).await?;
```

If some files can't be deleted, `delete_many` still deletes the others. The
error lists the ones that are left:

```rust
use chyabrung::storage::DeleteFailed;

if let Err(e) = storage::delete_many(&paths).await {
    let Some(failed) = e.downcast_ref::<DeleteFailed>() else { return Err(e) };
    for (path, reason) in failed.failures() {
        tracing::warn!("{path} is still there: {reason}");
    }
}
```

## Directories

```rust
let reports: Vec<String> = storage::files("reports")?.try_collect().await?;
```

| Function | What it lists |
|---|---|
| `files(dir)` | files in the directory |
| `all_files(dir)` | files in it and in all its subdirectories |
| `directories(dir)` | subdirectories |
| `all_directories(dir)` | subdirectories, and theirs |

An empty path lists the whole disk. For very long lists, take the paths one by
one with `while let Some(path) = files.try_next().await?`.

```rust
storage::make_directory("reports/2026").await?;
storage::delete_directory("reports/2025").await?;   // with everything in it
```

## Testing

`storage::fake` replaces a disk, `s3` too, with an empty temporary folder until
the test ends. Other tests are not affected:

```rust
use chyabrung_testing::{TestClient, TestFile};

#[chyabrung::test]
async fn users_can_upload_an_avatar() {
    let disk = storage::fake("public").unwrap();
    let c = TestClient::new(app());

    c.post("/avatar").attach("avatar", TestFile::image("me.png")).send().await.assert_redirect("/profile");

    disk.assert_exists("avatars/1.png").await;
}
```

There are also `assert_missing(path)` and `assert_contents(path, "...")`, and
the fake has all methods of a disk.

## Your own kind of disk

Implement `storage::Driver` and add it with
`.add_disk("ftp", Disk::custom(FtpDriver::new()))`.

Two methods are worth adding, though they are optional. `read_range` reads a part
of a file without the rest. `places` names where a file really is, so that moving
it between two disks that lead to the same place doesn't delete it.

## Safety

- Files on a local disk that a browser would run as a page (HTML, SVG) are
  sent with a `sandbox` policy, so an uploaded one can't run scripts on your site.
- Hidden files (names starting with `.`) are never served from public disks.
- Links that lead out of a disk's folder are refused.
