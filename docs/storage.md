# File storage

Enable the `storage` feature. One API covers local disk, Amazon S3,
Cloudflare R2 and any S3-compatible service (MinIO, Backblaze B2,
DigitalOcean Spaces).

```rust
let disk = Storage::local("storage/public", "/storage");          // pair with .static_files("/storage", "storage/public")
let disk = Storage::r2(&account_id, "my-bucket", &key_id, &secret);
let disk = Storage::s3(S3Config {
    bucket: "my-bucket".into(),
    region: "eu-west-1".into(),
    endpoint: None,                     // Some("http://localhost:9000") for MinIO
    access_key: key, secret_key: secret,
    path_style: false,
    public_url: Some("https://cdn.example.com".into()),
});
let disk = Storage::from_env()?;        // FILESYSTEM_DISK=local|s3 (see below)

App::new().state(disk)
```

```rust
disk.put("avatars/7.png", bytes).await?;                 // content type from the extension
disk.put_with_type("exports/a.csv", csv, "text/csv").await?;
disk.put_file("backups/db.sqlite", "app.db").await?;
let data = disk.get("avatars/7.png").await?;            // 404 error if missing
let text = disk.get_string("notes.txt").await?;
disk.exists("avatars/7.png").await?;
disk.delete("avatars/7.png").await?;
disk.list("avatars/").await?;
let url = disk.url("avatars/7.png");                     // public URL
let link = disk.temporary_url("invoices/7.pdf", Duration::from_secs(600))?;   // expiring link (s3 disk only)
```

Uploading from a form:

```rust
async fn avatar(Auth(u): Auth, State(disk): State<Storage>, mut form: Multipart) -> Result<String> {
    let field = form.next_field().await?.ok_or_else(|| Error::bad_request("no file"))?;
    let key = format!("avatars/{}.png", u.id);
    disk.put(&key, field.bytes().await?).await?;
    Ok(disk.url(&key))
}
```

Files on the local disk are served from your own domain. Pick the extension
yourself, or accept only a list of safe types: an uploaded `.html` or `.svg`
file could otherwise run JavaScript on your site. `Field::save_to_dir` drops
such extensions, and static files are sent with `X-Content-Type-Options:
nosniff` (and a `sandbox` policy for SVG and XML).

`temporary_url` needs the s3 disk: local files have no expiring links, so it
returns an error rather than a permanent public one. Keep private files
outside the public folder and send them from a handler that checks access.

Environment variables for `Storage::from_env()`. `FILESYSTEM_DISK` picks the disk:

| `FILESYSTEM_DISK` | variables |
|--------|-----------|
| `local` (default) | files under `storage/app/public`, served at `/storage` |
| `s3` | `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, `AWS_DEFAULT_REGION`, `AWS_BUCKET`, `AWS_ENDPOINT`, `AWS_URL` (public base URL), `AWS_USE_PATH_STYLE_ENDPOINT` |

`s3` works with any S3-compatible service: set `AWS_ENDPOINT` for MinIO,
DigitalOcean Spaces or Cloudflare R2 (`https://<account>.r2.cloudflarestorage.com`,
region `auto`).

```dotenv
FILESYSTEM_DISK=s3
AWS_ACCESS_KEY_ID=...
AWS_SECRET_ACCESS_KEY=...
AWS_DEFAULT_REGION=auto
AWS_BUCKET=uploads
AWS_ENDPOINT=https://<account>.r2.cloudflarestorage.com
AWS_URL=https://files.example.com
AWS_USE_PATH_STYLE_ENDPOINT=true
```

Requests are signed with AWS Signature V4. The implementation is verified
against AWS's published test vectors. Paths with `..` are rejected.
Implement the `Driver` trait for other backends.
