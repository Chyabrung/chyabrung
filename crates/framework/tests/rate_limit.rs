use chyabrung::jobs::{Job, JobContext, Queue, Worker};
use chyabrung::prelude::*;
use chyabrung_testing::{freeze_time, travel, TestClient};

async fn ok() -> &'static str {
    "ok"
}

async fn by_plan(req: Request, next: Next) -> Response {
    let max = if req.header("x-plan") == Some("pro") { 3 } else { 1 };
    Throttle::per_minute(max).bucket("plan").by("team:1").handle(req, next).await
}

async fn invite() -> Result<&'static str> {
    rate_limit::attempt("invite", Limit::per_minute(2)).await??;
    Ok("invited")
}

fn routes(route: &mut Route) {
    route.post("/messages", ok).middleware(Throttle::per_minute(2));
    route.post("/comments", ok).middleware(Throttle::per_minute(2));
    route.post("/uploads", ok).middleware(Throttle::per_minute(2).bucket("uploads"));
    route.post("/signups", ok).middleware(Throttle::per_minute(2).bucket("signups").global());
    route.post("/exports", ok).middleware(Throttle::per_minute(2).bucket("exports").and(Limit::per_day(3)));
    route.get("/plan", ok).middleware(by_plan);
    route.post("/invite", invite);
    route.prefix("/api").middleware(Throttle::per_minute(1)).group(|route| {
        route.get("/posts", ok);
        route.get("/status", ok).without_middleware::<Throttle>();
    });
}

fn client() -> TestClient {
    TestClient::new(App::bare().routes(routes))
}

const ANN: [u8; 4] = [203, 0, 113, 7];
const BEN: [u8; 4] = [203, 0, 113, 8];

#[chyabrung::test]
async fn each_client_has_its_own_limit() {
    freeze_time();
    let c = client();
    c.post("/messages").with_ip(ANN).send().await.assert_ok().assert_header("x-ratelimit-limit", "2").assert_header("x-ratelimit-remaining", "1");
    c.post("/comments").with_ip(ANN).send().await.assert_ok();
    let full = c.post("/messages").with_ip(ANN).send().await.assert_status(429);
    let full = full.assert_header("x-ratelimit-remaining", "0").assert_header("retry-after", "30");
    full.assert_see("Please try again in 30 seconds");
    c.post("/uploads").with_ip(ANN).send().await.assert_ok();
    c.post("/messages").with_ip(BEN).send().await.assert_ok();
    travel(30.seconds());
    c.post("/messages").with_ip(ANN).send().await.assert_ok();
    c.post("/messages").with_ip(ANN).send().await.assert_status(429);
}

#[chyabrung::test]
async fn users_are_counted_by_id() {
    let c = client();
    let send = |id: &str, ip: [u8; 4]| c.post("/messages").with_ip(ip).acting_as(Identity::new(id)).send();
    send("1", ANN).await.assert_ok();
    send("1", BEN).await.assert_ok();
    send("1", ANN).await.assert_status(429);
    send("2", ANN).await.assert_ok();
}

#[chyabrung::test]
async fn global_several_and_chosen_limits() {
    let c = client();
    c.post("/signups").with_ip(ANN).send().await.assert_ok();
    c.post("/signups").with_ip(BEN).send().await.assert_ok();
    c.post("/signups").with_ip([1, 1, 1, 1]).send().await.assert_status(429);

    for _ in 0..2 {
        c.post("/exports").send().await.assert_ok();
    }
    c.post("/exports").send().await.assert_status(429);
    travel(1.minutes());
    c.post("/exports").send().await.assert_ok().assert_header("x-ratelimit-limit", "3");
    c.post("/exports").send().await.assert_status(429).assert_header("x-ratelimit-limit", "3");

    c.get("/plan").send().await.assert_ok();
    c.get("/plan").send().await.assert_status(429);
    c.get("/plan").header("x-plan", "pro").send().await.assert_status(429);
    travel(1.minutes());
    for _ in 0..3 {
        c.get("/plan").header("x-plan", "pro").send().await.assert_ok();
    }
}

#[chyabrung::test]
async fn a_route_can_leave_a_group_limit() {
    let c = client();
    c.get("/api/posts").send().await.assert_ok();
    c.get("/api/posts").send().await.assert_status(429);
    for _ in 0..3 {
        c.get("/api/status").send().await.assert_ok();
    }
    let table = App::bare().routes(routes).route_table();
    let of = |path: &str| table.iter().find(|r| r.path == path).unwrap().middleware.clone();
    assert_eq!(of("/api/posts"), ["throttle"]);
    assert!(of("/api/status").is_empty());
}

#[chyabrung::test]
async fn in_your_own_code() -> Result<()> {
    let c = client();
    c.post("/invite").send().await.assert_ok();
    c.post("/invite").send().await.assert_ok();
    c.post("/invite").send().await.assert_status(429);
    rate_limit::clear("invite").await?;
    c.post("/invite").send().await.assert_ok();

    let limit = Limit::per_hour(1);
    rate_limit::check("coupon", limit).await??;
    rate_limit::check("coupon", limit).await??;
    rate_limit::hit("coupon", limit).await?;
    assert!(rate_limit::check("coupon", limit).await?.is_err());
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct Newsletter;

#[async_trait]
impl Job for Newsletter {
    const NAME: &'static str = "newsletter";

    fn max_attempts(&self) -> u32 {
        1
    }

    async fn handle(&self, _ctx: &JobContext) -> Result<()> {
        rate_limit::attempt("newsletter", Limit::per_minute(1)).await??;
        Ok(())
    }
}

#[chyabrung::test]
async fn a_limited_job_waits_and_does_not_fail() -> Result<()> {
    let queue = Queue::memory();
    queue.dispatch(Newsletter).await?;
    queue.dispatch(Newsletter).await?;
    let worker = Worker::new(queue.clone()).register::<Newsletter>();
    worker.drain().await?;
    assert_eq!((queue.size().await?, queue.failed().await?.len()), (1, 0));
    travel(61.seconds());
    worker.drain().await?;
    assert_eq!((queue.size().await?, queue.failed().await?.len()), (0, 0));
    Ok(())
}
