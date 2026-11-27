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

## Pull requests

- Keep each pull request focused on one change.
- Add or update tests and docs alongside code changes.
- Make sure tests, clippy and rustfmt pass before submitting.

By contributing, you agree that your contributions are dual licensed under
MIT or Apache-2.0, as described in the project README.
