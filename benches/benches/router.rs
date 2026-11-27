//! In-process request dispatch: Chyabrung vs Axum.
//!
//! `cargo bench -p chyabrung-benches`

use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion};
use http::Request;
use tower::ServiceExt;

fn bench(c: &mut Criterion) {
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("runtime");
    let chy = chyabrung_benches::chyabrung_app().into_service().expect("chyabrung app");
    let ax = chyabrung_benches::axum_app();

    let cases = [("plaintext", "/"), ("json", "/json"), ("path_param", "/users/42"), ("deep_route", "/filler/49/items/7"), ("not_found", "/nope")];
    let mut group = c.benchmark_group("dispatch");
    for (name, path) in cases {
        group.bench_with_input(BenchmarkId::new("chyabrung", name), &path, |b, &path| {
            b.to_async(&rt).iter(|| async {
                let req = Request::builder().uri(path).body(chyabrung::Body::empty()).expect("req");
                let res = chy.call(req).await;
                let _ = res.into_body().to_bytes().await;
            })
        });
        group.bench_with_input(BenchmarkId::new("axum", name), &path, |b, &path| {
            b.to_async(&rt).iter(|| async {
                let req = Request::builder().uri(path).body(axum::body::Body::empty()).expect("req");
                let res = ax.clone().oneshot(req).await.expect("axum");
                let _ = axum::body::to_bytes(res.into_body(), usize::MAX).await;
            })
        });
    }
    group.finish();
}

criterion_group!(benches, bench);
criterion_main!(benches);
