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
let disk = Storage::from_env()?;        // STORAGE_DRIVER=local|s3|r2 (see below)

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
let link = disk.temporary_url("invoices/7.pdf", Duration::from_secs(600))?;   // presigned (S3/R2)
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

Environment variables for `Storage::from_env()`:

| driver | variables |
|--------|-----------|
| `local` | `STORAGE_ROOT` (default `storage/app/public`), `STORAGE_URL` (default `/storage`) |
| `s3` | `S3_BUCKET`, `S3_REGION`, `S3_ENDPOINT`, `S3_ACCESS_KEY`, `S3_SECRET_KEY`, `S3_PUBLIC_URL` |
| `r2` | `R2_ACCOUNT_ID`, `R2_BUCKET`, `R2_ACCESS_KEY`, `R2_SECRET_KEY`, `R2_PUBLIC_URL` |

Requests are signed with AWS Signature V4. The implementation is verified
against AWS's published test vectors. Paths with `..` are rejected.
Implement the `Driver` trait for other backends.
