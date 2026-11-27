# Contributing

Thanks for helping improve Chyabrung! Bug reports, documentation, examples
and code are all welcome. For larger changes, please open an
[issue](https://github.com/Chyabrung/chyabrung/issues) first so we can agree
on the approach.

## Set up

You need Rust 1.80 or newer.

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

## Run the examples

```sh
cargo run -p hello                            # routing, state, database, JSON
cargo run -p rest-api                         # JSON API with JWT auth
cargo run -p fullstack-app --bin fullstack    # SSR pages, islands, server functions
cargo run -p saas-multitenant                 # subdomain tenancy, roles, queued mail
```

## Benchmarks

```sh
cargo bench -p chyabrung-benches              # in-process dispatch
./benches/load.sh                             # HTTP load test with oha (load.ps1 on Windows)
```

See [benchmarks.md](benchmarks.md) for methodology and results.

## Documentation website

The pages in `docs/` are also served as a documentation website, with a
sectioned sidebar, an "On this page" outline, highlighted code with copy
buttons, and light and dark themes:

```sh
cargo run -p website                                   # http://127.0.0.1:2008/docs
cargo run -p website -- --export dist/site             # static site
cargo run -p website -- --export dist/site --base /chyabrung   # hosted under a sub-path (GitHub Pages)
```

Pages are re-read on every request, so edits show up when you refresh.
The sidebar order lives in `docs/nav.toml`. A new page needs an entry there
to appear in the navigation.

## Pull requests

- Keep each pull request focused on one change.
- Add or update tests and docs alongside code changes.
- Make sure tests, clippy and rustfmt pass before submitting.

By contributing, you agree that your contributions are dual licensed under
MIT or Apache-2.0, as described in the project README.
