use super::*;
use chyabrung_core::reexports::tokio;
use std::sync::atomic::AtomicUsize;

async fn nothing() {}

/// The expression, and the next three runs after 2026-12-30 10:07 UTC (a Wednesday).
fn plan(set: impl FnOnce(&mut Task) -> &mut Task) -> (String, Vec<String>) {
    let mut schedule = Schedule::default();
    set(schedule.call(nothing));
    let task = checked(schedule.finish()).unwrap().remove(0);
    let mut at = "2026-12-30T10:07:00Z".parse::<Timestamp>().unwrap().as_second();
    let mut runs = Vec::new();
    for _ in 0..3 {
        at = task.next(at).unwrap();
        assert!(task.is_due(at - 1, at), "{} at {at}", task.expression());
        runs.push(task.local(at).unwrap().format("%m-%d %H:%M"));
    }
    (task.expression(), runs)
}

#[test]
fn frequencies() {
    #[allow(clippy::type_complexity)]
    let cases: Vec<(fn(&mut Task) -> &mut Task, &str, [&str; 3])> = vec![
        (|t| t, "* * * * *", ["12-30 10:08", "12-30 10:09", "12-30 10:10"]),
        (|t| t.every_five_minutes(), "*/5 * * * *", ["12-30 10:10", "12-30 10:15", "12-30 10:20"]),
        (|t| t.hourly_at(17), "17 * * * *", ["12-30 10:17", "12-30 11:17", "12-30 12:17"]),
        (|t| t.every_six_hours(), "0 */6 * * *", ["12-30 12:00", "12-30 18:00", "12-31 00:00"]),
        (|t| t.daily(), "0 0 * * *", ["12-31 00:00", "01-01 00:00", "01-02 00:00"]),
        (|t| t.twice_daily_at(1, 13, 15), "15 1,13 * * *", ["12-30 13:15", "12-31 01:15", "12-31 13:15"]),
        (|t| t.weekly(), "0 0 * * 0", ["01-03 00:00", "01-10 00:00", "01-17 00:00"]),
        (|t| t.weekly().mondays().at("13:00"), "0 13 * * 1", ["01-04 13:00", "01-11 13:00", "01-18 13:00"]),
        (|t| t.weekly_on(Weekday::Monday, "8:00"), "0 8 * * 1", ["01-04 08:00", "01-11 08:00", "01-18 08:00"]),
        (|t| t.monthly_on(4, "15:00"), "0 15 4 * *", ["01-04 15:00", "02-04 15:00", "03-04 15:00"]),
        (|t| t.last_day_of_month("15:00"), "0 15 L * *", ["12-31 15:00", "01-31 15:00", "02-28 15:00"]),
        (|t| t.quarterly(), "0 0 1 */3 *", ["01-01 00:00", "04-01 00:00", "07-01 00:00"]),
        (|t| t.yearly_on(6, 1, "17:00"), "0 17 1 6 *", ["06-01 17:00", "06-01 17:00", "06-01 17:00"]),
        (|t| t.hourly().weekends(), "0 * * * 0,6", ["01-02 00:00", "01-02 01:00", "01-02 02:00"]),
        (|t| t.hourly().between("23:00", "01:00"), "0 * * * *", ["12-30 23:00", "12-31 00:00", "12-31 01:00"]),
        (|t| t.hourly().unless_between("11:00", "22:59"), "0 * * * *", ["12-30 23:00", "12-31 00:00", "12-31 01:00"]),
        (|t| t.daily_at("08:00").timezone("Asia/Kathmandu"), "0 8 * * *", ["12-31 08:00", "01-01 08:00", "01-02 08:00"]),
        (|t| t.cron("*/20 8-9 * * MON-FRI"), "*/20 8,9 * * 1-5", ["12-31 08:00", "12-31 08:20", "12-31 08:40"]),
        (|t| t.cron("0 0 1 * 7"), "0 0 1 * 0", ["01-01 00:00", "01-03 00:00", "01-10 00:00"]),
    ];
    for (set, expression, runs) in cases {
        assert_eq!(plan(set), (expression.to_string(), runs.map(String::from).to_vec()));
    }
}

#[test]
fn several_times_a_minute() {
    let mut schedule = Schedule::default();
    let task = schedule.call(nothing).every_ten_seconds();
    assert_eq!(task.next(1003), Some(1010));
    assert!(task.is_due(1009, 1010) && !task.is_due(1010, 1019) && task.is_due(1010, 1021));
}

#[test]
fn mistakes_say_where_they_are() {
    let problem = |set: fn(&mut Schedule) -> &mut Task| {
        let mut schedule = Schedule::default();
        set(&mut schedule);
        checked(schedule.finish()).unwrap_err().message().to_string()
    };
    let message = problem(|s| s.call(nothing).daily_at("25:00"));
    assert!(message.contains("tests.rs:") && message.contains("`25:00` is not a time"), "{message}");
    assert!(problem(|s| s.call(nothing).cron("* * *")).contains("it needs 5 fields"));
    assert!(problem(|s| s.call(nothing).cron("61 * * * *")).contains("61 is not between 0 and 59"));
    assert!(problem(|s| s.call(nothing).monthly_on(32, "1:00")).contains("there is no day 32"));
    assert!(problem(|s| s.timezone("Nepal").call(nothing).daily()).contains("`Nepal` is not a timezone"));
    let twice = problem(|s| {
        s.call(nothing).daily().without_overlapping();
        s.call(nothing).hourly()
    });
    assert!(twice.contains("two tasks are called `nothing`"), "{twice}");
}

#[test]
fn an_app_and_its_plugins_share_one_schedule() {
    let app = App::bare()
        .schedule(|s| {
            s.timezone("Asia/Kathmandu").call(nothing).name("plugin").daily();
        })
        .schedule(|s| {
            s.call(nothing).name("app").daily();
        });
    let planned = app.state_map().get::<Planned>().unwrap().0.lock().unwrap().clone();
    let tasks: Vec<_> = planned.iter().map(|t| (t.name.as_str(), t.timezone.as_deref().unwrap())).collect();
    assert_eq!(tasks, [("plugin", "Asia/Kathmandu"), ("app", "UTC")]);
}

fn count(n: &Arc<AtomicUsize>) -> impl Fn() -> std::future::Ready<()> + Send + Sync + Clone + 'static {
    let n = n.clone();
    move || {
        n.fetch_add(1, Ordering::SeqCst);
        std::future::ready(())
    }
}

#[tokio::test]
async fn runs_until_stopped_and_waits_for_the_last_run() {
    let [ticks, skipped, good, bad, slow] = std::array::from_fn(|_| Arc::new(AtomicUsize::new(0)));
    let mut schedule = Schedule::default();
    schedule.call(count(&ticks)).every_second().on_success(count(&good));
    schedule.call(|| async { std::panic::panic_any("on purpose too") as () }).every_second();
    schedule.call(count(&skipped)).every_second().skip(|| async { true });
    schedule.call(count(&skipped)).every_second().when(|| async { Ok::<_, Error>(false) });
    let failed = bad.clone();
    schedule.call(|| async { Err::<(), _>(Error::conflict("on purpose")) }).every_second().on_failure(move |e| {
        assert_eq!(e.message(), "on purpose");
        count(&failed)()
    });
    let done = slow.clone();
    let state = move |chyabrung_core::State(ms): chyabrung_core::State<u64>| {
        let done = done.clone();
        async move {
            tokio::time::sleep(Duration::from_millis(ms)).await;
            done.fetch_add(1, Ordering::SeqCst);
        }
    };
    schedule.call(state).every_second().without_overlapping();
    let service = App::bare().state(1500u64).into_service().unwrap();
    let (stop, stopped) = watch::channel(false);
    let runner = tokio::spawn(run(checked(schedule.finish()).unwrap(), service, stopped));
    tokio::time::sleep(Duration::from_millis(2300)).await;
    stop.send(true).unwrap();
    runner.await.unwrap();
    let seen = |n: &Arc<AtomicUsize>| n.load(Ordering::SeqCst);
    assert!((2..=3).contains(&seen(&ticks)), "{}", seen(&ticks));
    assert_eq!((seen(&good), seen(&bad), seen(&skipped)), (seen(&ticks), seen(&ticks), 0));
    assert!((1..=2).contains(&seen(&slow)), "slow runs never overlap, and the last one finished: {}", seen(&slow));
}

#[cfg(feature = "db")]
#[tokio::test]
async fn one_of_several_servers_runs_it() {
    let runs = Arc::new(AtomicUsize::new(0));
    let cache = chyabrung_db::CacheStore::memory();
    let mut schedule = Schedule::default();
    schedule.call(count(&runs)).name("report").hourly().on_one_runner();
    let task = checked(schedule.finish()).unwrap().remove(0);
    for at in [3600, 3600, 3600, 7200] {
        let service = App::bare().state(cache.clone()).into_service().unwrap();
        let own = Task { running: Arc::default(), ..task.clone() };
        own.start(service, at).await;
    }
    assert_eq!(runs.load(Ordering::SeqCst), 2);
}

#[cfg(feature = "jobs")]
#[tokio::test]
async fn jobs_go_on_the_queue() {
    use chyabrung_jobs::{async_trait, Job, JobContext, Queue};
    #[derive(serde::Serialize, serde::Deserialize)]
    struct Digest;
    #[async_trait]
    impl Job for Digest {
        const NAME: &'static str = "digest";
        async fn handle(&self, _: &JobContext) -> Result<()> {
            Ok(())
        }
    }
    let queue = Queue::memory();
    let service = App::bare().state(queue.clone()).into_service().unwrap();
    let mut schedule = Schedule::default();
    schedule.job(Digest).daily();
    schedule.job_on("emails", Digest).daily().name("mail");
    for task in checked(schedule.finish()).unwrap() {
        task.start(service.clone(), 0).await;
    }
    assert_eq!((queue.size().await.unwrap(), queue.on("emails").size().await.unwrap()), (1, 1));
}
