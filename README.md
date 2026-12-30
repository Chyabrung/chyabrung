<div align="center">

<h1><picture><source media="(prefers-color-scheme: dark)" srcset="https://github.com/Chyabrung/chyabrung/raw/main/docs/assets/logo-dark.svg?sanitize=true"><img src="https://github.com/Chyabrung/chyabrung/raw/main/docs/assets/logo.svg?sanitize=true" alt="Chyabrung" width="480"></picture></h1>

### Build with rhythm. The fullstack web framework for Rust.

[![Crates.io](https://img.shields.io/crates/v/chyabrung.svg)](https://crates.io/crates/chyabrung)
[![Total downloads](https://img.shields.io/crates/d/chyabrung.svg?label=total%20downloads)](https://crates.io/crates/chyabrung)
[![Docs.rs](https://img.shields.io/docsrs/chyabrung)](https://docs.rs/chyabrung)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![MSRV](https://img.shields.io/badge/rust-1.94%2B-orange.svg)](https://www.rust-lang.org)

</div>

## About Chyabrung

Chyabrung is a fullstack web framework for Rust. It brings everything a modern
web application needs into one framework: a fast HTTP server, routing,
middleware, an expressive ORM with migrations, authentication, validation,
HTML views with Rust scripts, live pages, React components, background jobs, scheduled tasks, mail, file
storage, multi-tenancy and a command-line tool that scaffolds, runs, builds
and deploys your app.

You write your backend, your API and your frontend in Rust, and the pieces are
designed to work together from the start, so you spend your time building your
product instead of wiring libraries together.

The name comes from the *chyabrung* (च्याब्रुङ), the traditional drum of the
Limbu people of Nepal: one instrument that keeps the whole ensemble in rhythm.

To learn more, visit [chyabrung.com](https://chyabrung.com) and read the [documentation](https://chyabrung.com/docs/overview/), starting with
[Getting started](https://chyabrung.com/docs/getting-started/), or browse the
[API reference](https://docs.rs/chyabrung).

## Why Chyabrung?

- ⚡ **Fast.** A lean Tokio and Hyper core with HTTP/1.1 and HTTP/2. See the [benchmarks](https://chyabrung.com/docs/benchmarks/).
- 🧩 **Truly fullstack.** HTML views on the server, live pages where `chy:click` calls a Rust function, `<script lang="rust">` for what runs in the browser, and React components where you want them.
- 🗄️ **Batteries included.** ORM, migrations, authentication, validation, background jobs, mail, an HTTP client, file storage and multi-tenancy out of the box.
- 🛠️ **Productive.** The `chy` CLI creates projects, hot-reloads during development and deploys to Docker, your own server, AWS or Cloudflare in one command, with health checks and rollback.
- 🪶 **Pay for what you use.** Every heavy subsystem sits behind a Cargo feature, so your app only compiles what it needs.
- 🔒 **Secure by default.** No unsafe code, Argon2id password hashing, CSRF protection and secure headers built in.
- 🤖 **Ready for AI agents.** [A skill, the docs as text and an MCP server](https://chyabrung.com/docs/ai-agents/) teach your assistant the framework.

See the full [feature list](https://chyabrung.com/docs/features/).

## Contributing

Thank you for considering contributing to Chyabrung! Bug reports,
documentation, examples and code are all welcome. Please open an
[issue](https://github.com/Chyabrung/chyabrung/issues) to discuss larger
changes before sending a pull request. The [contributing guide](https://chyabrung.com/docs/contributing/)
explains how to build, test and benchmark the project.

## Security Vulnerabilities

If you discover a security vulnerability in Chyabrung, please **do not** open a
public issue. Report it privately through
[GitHub security advisories](https://github.com/Chyabrung/chyabrung/security/advisories/new)
instead. All security vulnerabilities will be promptly addressed.

## License

Chyabrung is open-source software licensed under either of the
[MIT license](https://github.com/Chyabrung/chyabrung/blob/main/LICENSE-MIT) or the [Apache License, Version 2.0](https://github.com/Chyabrung/chyabrung/blob/main/LICENSE-APACHE),
at your option.

---

<div align="center">

**Crafted with ❤️ in the hills of Nepal** <img src="https://github.com/Chyabrung/chyabrung/raw/main/docs/assets/nepal-flag.svg?sanitize=true" alt="Flag of Nepal" height="18" align="top">

<sub>Like the beat of the chyabrung, may your code always find its rhythm. <img src="https://github.com/Chyabrung/chyabrung/raw/main/docs/assets/favicon.svg?sanitize=true" alt="" width="16"></sub>

</div>
