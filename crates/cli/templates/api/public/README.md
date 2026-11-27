# public/

Static files that are served as-is: images, icons, `robots.txt`, downloads.

A file at `public/logo.png` is available at `http://127.0.0.1:2007/assets/logo.png`.

- Files uploaded by users do not go here: they are saved in `storage/public/`
  (created automatically, not committed to git).
- Hidden files (names starting with `.`) are never served.
