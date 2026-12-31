# Contributing

Thanks for helping improve Chyabrung! Bug reports, documentation, examples
and code are all welcome. For larger changes, please open an
[issue](https://github.com/Chyabrung/chyabrung/issues) first so we can agree
on the approach.

## Set up

You need Rust 1.94 or newer.

```sh
git clone https://github.com/Chyabrung/chyabrung
cd chyabrung
cargo build --workspace
```

## Test and lint

```sh
cargo test --workspace --all-features
cargo clippy --workspace --all-targets --all-features
cargo fmt --all
```

## Browser tests

`browser-tests/` opens real pages in Chrome, Firefox and Safari (WebKit). Run them after
a change to `browser.js`, `dev.js`, `sw.js`, the components or the Rust script crate. You
need Node.js, once with the browsers:

```sh
rustup target add wasm32-unknown-unknown
cd browser-tests
npm install
npx playwright install chromium firefox webkit
```

Then:

```sh
npm test                                    # everything, in all three
npx playwright test --project=safari        # one browser, without building again
npx playwright test -g "dialog" --headed    # one test, to watch
```

The pages are in `browser-tests/app`, a small app without a database. Every test uses
its own `/{room}/…`, so tests can run at the same time.

## Benchmarks

```sh
cargo bench -p chyabrung-benches              # in-process dispatch
./benches/load.sh                             # HTTP load test with oha (load.ps1 on Windows)
```

See [benchmarks.md](benchmarks.md) for methodology and results.

## Website

<https://chyabrung.com> is a Chyabrung app in `website/`: the home page, and the pages in
`docs/` with a sidebar, an "On this page" outline and code with copy buttons.

```sh
rustup target add wasm32-unknown-unknown     # once, for the Rust scripts
cd website
chy dev                                      # http://127.0.0.1:2008
chy build --static                           # the pages as files in dist/site
```

Refresh the browser to see an edit in `docs/`. The sidebar order lives in
`docs/nav.toml`. A new page needs an entry there to appear in the navigation.

Publishing a GitHub release publishes the site; a push to `main` does not
(`.github/workflows/website.yml`).

## Versions and branches

`main` is the next version. When work on a new major version begins, the one before gets
its own branch, made from its last release:

```sh
git switch -c 1.x v1.4.2
git push -u origin 1.x
```

Only fixes go into `1.x`. Fix a bug on `main` first, then copy the fix:

```sh
git switch 1.x
git cherry-pick -x <commit>
```

After 1.0, nothing public is removed or renamed in a minor release. Keep the old name, and
let the compiler say what to use:

```rust
#[deprecated(since = "1.2.0", note = "use `new_name`")]
pub fn old_name() {}
```

It can go in the next major version. [Supported versions](support.md) says how long each
branch gets fixes.

## Release a version

1. Run the tests, clippy and the browser tests.
2. Look for changes that break apps. This compares the public API with the last release on
   crates.io:

   ```sh
   cargo install cargo-semver-checks --locked   # once
   cargo semver-checks --workspace
   ```

   A crate that was never released has nothing to compare with: leave it out with
   `--exclude <crate>`. The check does not see everything. Changed behavior, macros, view
   syntax and commands need your own eyes.
3. Set the new version in `Cargo.toml`, and write a "From … to …" part in
   [upgrading.md](upgrading.md).
4. Commit, then try it and publish:

   ```sh
   cargo publish --workspace --dry-run
   cargo publish --workspace
   ```
5. Tag it and write the release notes:

   ```sh
   git tag v1.4.3
   git push origin 1.x v1.4.3              # or `main` instead of `1.x`
   gh release create v1.4.3 --latest=false # only for an older major version
   ```

   For the newest version, leave out `--latest=false`.

## Pull requests

- Keep each pull request focused on one change.
- Add or update tests and docs alongside code changes.
- Make sure tests, clippy and rustfmt pass before submitting.

By contributing, you agree that your contributions are dual licensed under
MIT or Apache-2.0, as described in the project README.
