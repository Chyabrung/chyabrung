# Benchmarks

Both frameworks serve **identical apps** (`benches/src/lib.rs`): a plaintext
route, a JSON route, a route with a typed path parameter, and 50 extra
routes so the router table is realistically sized.

## In-process dispatch (criterion)

`cargo bench -p chyabrung-benches` sends a request through each
framework's full service stack (routing, extraction, handler, response
building, body collection) without the network.

Measured on an AMD Ryzen 7 7735HS (8 cores / 16 threads), Windows 11, Rust 1.99,
release profile (`lto = "thin"`, `codegen-units = 1`), Axum 0.8. Median time per request:

| case | Chyabrung | Axum |
|------|-----------|------|
| plaintext `GET /` | 2.03 µs | **1.00 µs** |
| JSON `GET /json` | 1.84 µs | **1.43 µs** |
| path param `GET /users/42` | 2.37 µs | **1.61 µs** |
| route #50 of a 53-route table | 2.03 µs | **1.25 µs** |
| unknown route (404) | 1.25 µs* | **639 ns** |

Measured with version 0.4.0. Chyabrung does more for every request: it adds an
`ETag`, so a browser is not sent the same page twice, and keeps the app and the
values of the request within reach of models and views. `App::without_etags()`
leaves out the first. A query to a database takes far longer than either.

\* Chyabrung's 404 builds a structured JSON error body
(`{"error":{"status":404,"code":"not_found","message":"No route for GET /nope"}}`);
Axum returns an empty body. Use `route.fallback(...)` for a cheaper custom 404.

What keeps it low:
- one shared `Arc` request context, inserted as a single extension per request;
- direct dispatch with no extra boxed future when there is no global middleware;
- `Arc<str>` route patterns, and no path or method clones unless the client
  asked for HTML (only HTML clients can get the dev error page);
- `Result<T, Error>` stays pointer-sized (`Error` is boxed internally);
- 4xx errors serialize from borrowed data straight to bytes.

## HTTP load test (oha)

```sh
./benches/load.sh        # Linux / macOS
./benches/load.ps1       # Windows
```

This builds `bench-servers` in release mode, which serves Chyabrung on
`:3001` and Axum on `:3002`. It then runs `oha -z 10s -c 128` against `/`,
`/json` and `/users/42` on both servers. `DURATION` and `CONNS` override the defaults.

Results of an earlier version on the same machine (loopback, client and servers sharing the
CPU, so absolute numbers are bounded by `oha` itself):

| route | Chyabrung req/s | Axum req/s | Chyabrung p99 | Axum p99 |
|-------|-----------------|------------|---------------|----------|
| `GET /` | 129,261 | 131,405 | 2.12 ms | 2.06 ms |
| `GET /json` | 136,174 | 132,170 | 2.01 ms | 2.08 ms |
| `GET /users/42` | 134,401 | 133,260 | 2.01 ms | 2.04 ms |

Over loopback both frameworks hit the same ceiling (~130k req/s, 8 s runs,
128 connections, 100% `200 OK`). The client and the OS network stack
saturate before either server does. That is why the in-process numbers
above are the better measure of framework overhead.

Treat loopback numbers as a smoke test. For publishable numbers, run the
servers and `oha` on separate machines, pin CPU frequency, and repeat each run.
