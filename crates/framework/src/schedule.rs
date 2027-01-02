//! Scheduled tasks: code that runs by itself at certain times.
//!
//! ```
//! # use chyabrung::prelude::*;
//! pub fn schedule(schedule: &mut Schedule) {
//!     schedule.call(clean_up).daily();
//!     schedule.call(send_report).weekly_on(Weekday::Monday, "08:00").timezone("Asia/Kathmandu");
//! }
//!
//! async fn clean_up() -> Result<()> {
//!     // Post::query().where_("draft", true).delete().await?;
//!     Ok(())
//! }
//! # async fn send_report() {}
//!
//! let app = App::new().schedule(schedule);
//! ```
//!
//! The tasks run inside the app, next to the server: there is no cron job to
//! set up. They can take the same arguments as a handler, such as
//! `State<Config>` or `Queue`. Times are UTC unless you choose a timezone.

mod cron;

pub use chyabrung_core::time::Weekday;

use chyabrung_core::handler::{into_endpoint, Endpoint, Handler};
use chyabrung_core::time::Timestamp;
use chyabrung_core::{App, AppService, Error, Result};
use cron::{Cron, ALL_DAYS};
use futures_util::future::BoxFuture;
use futures_util::FutureExt;
use std::future::Future;
use std::panic::Location;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;

use crate::futures_util;

/// The tasks of an app. See the [module docs](self).
#[derive(Debug, Default)]
pub struct Schedule {
    tasks: Vec<Task>,
    timezone: Option<String>,
}

type Check = Arc<dyn Fn() -> BoxFuture<'static, Result<bool>> + Send + Sync>;
type Hook = Arc<dyn Fn() -> BoxFuture<'static, ()> + Send + Sync>;
type FailureHook = Arc<dyn Fn(Error) -> BoxFuture<'static, ()> + Send + Sync>;

/// One task, made by [`Schedule::call`]. Without a time it runs every minute.
#[derive(Clone)]
pub struct Task {
    name: String,
    run: Endpoint,
    cron: Cron,
    /// Seconds between runs, for tasks that run more than once a minute.
    every: Option<u32>,
    windows: Vec<(u32, u32, bool)>,
    timezone: Option<String>,
    environments: Vec<String>,
    checks: Vec<(Check, bool)>,
    alone: bool,
    one_runner: bool,
    on_success: Vec<Hook>,
    on_failure: Vec<FailureHook>,
    running: Arc<AtomicBool>,
    at: &'static Location<'static>,
    problems: Vec<String>,
}

impl std::fmt::Debug for Task {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Task").field("name", &self.name).field("when", &self.expression()).finish_non_exhaustive()
    }
}

/// What `when` and `skip` can return: a `bool`, or a `Result` of one.
pub trait Answer {
    #[doc(hidden)]
    fn answer(self) -> Result<bool>;
}

impl Answer for bool {
    fn answer(self) -> Result<bool> {
        Ok(self)
    }
}

impl<E: Into<Error>> Answer for std::result::Result<bool, E> {
    fn answer(self) -> Result<bool> {
        self.map_err(Into::into)
    }
}

impl Schedule {
    /// Run an async function: `schedule.call(clean_up).daily()`. Its arguments
    /// come from the app, as in a handler, and it returns nothing or a `Result`.
    #[track_caller]
    pub fn call<H: Handler<T>, T: 'static>(&mut self, task: H) -> &mut Task {
        let (kind, at) = (std::any::type_name::<H>(), Location::caller());
        // A closure has no name of its own: `schedule.rs:12`.
        let name = if kind.contains("{{closure}}") {
            let file = at.file().rsplit(['/', '\\']).next().unwrap_or_default();
            format!("{file}:{}", at.line())
        } else {
            chyabrung_core::middleware::short_type_name(kind)
        };
        self.add(name, into_endpoint(task), at)
    }

    /// Put a job on the queue: `schedule.job(SendDigest).mondays().at("08:00")`.
    /// Best for work that takes long or must be tried again when it fails.
    #[cfg(feature = "jobs")]
    #[track_caller]
    pub fn job<J: chyabrung_jobs::Job>(&mut self, job: J) -> &mut Task {
        self.dispatch(job, None)
    }

    /// Like [`job`](Self::job), on another queue: `schedule.job_on("emails", SendDigest)`.
    #[cfg(feature = "jobs")]
    #[track_caller]
    pub fn job_on<J: chyabrung_jobs::Job>(&mut self, queue: &str, job: J) -> &mut Task {
        self.dispatch(job, Some(queue.to_string()))
    }

    #[cfg(feature = "jobs")]
    #[track_caller]
    fn dispatch<J: chyabrung_jobs::Job>(&mut self, job: J, on: Option<String>) -> &mut Task {
        let job = Arc::new(job);
        let task = move |queue: chyabrung_jobs::Queue| {
            let (job, on) = (job.clone(), on.clone());
            async move {
                let queue = on.map_or_else(|| queue.clone(), |name| queue.on(&name));
                queue.dispatch(serde_json::from_value::<J>(serde_json::to_value(&*job)?)?).await.map(|_| ())
            }
        };
        self.add(J::NAME.to_string(), into_endpoint(task), Location::caller())
    }

    /// The timezone of all tasks that don't choose one: `schedule.timezone("Asia/Kathmandu")`.
    pub fn timezone(&mut self, name: &str) -> &mut Self {
        self.timezone = Some(name.to_string());
        self
    }

    fn add(&mut self, name: String, run: Endpoint, at: &'static Location<'static>) -> &mut Task {
        let i = self.tasks.len();
        self.tasks.push(Task {
            name,
            run,
            cron: Cron::default(),
            every: None,
            windows: Vec::new(),
            timezone: None,
            environments: Vec::new(),
            checks: Vec::new(),
            alone: false,
            one_runner: false,
            on_success: Vec::new(),
            on_failure: Vec::new(),
            running: Arc::default(),
            at,
            problems: Vec::new(),
        });
        &mut self.tasks[i]
    }

    /// The tasks, each with its timezone.
    fn finish(mut self) -> Vec<Task> {
        for task in &mut self.tasks {
            let zone = task.timezone.get_or_insert_with(|| self.timezone.clone().unwrap_or_else(|| "UTC".into()));
            if !chyabrung_core::time::is_timezone(zone) {
                let problem = format!("`{zone}` is not a timezone; use a name like `Asia/Kathmandu`");
                task.problems.push(problem);
            }
        }
        self.tasks
    }
}

/// The tasks of an app and its plugins together.
#[derive(Clone, Default)]
struct Planned(Arc<std::sync::Mutex<Vec<Task>>>);

/// The tasks, or what is wrong with them.
fn checked(tasks: Vec<Task>) -> Result<Vec<Task>> {
    for (i, task) in tasks.iter().enumerate() {
        if let Some(problem) = task.problems.first() {
            return Err(Error::internal(format!("The schedule in {}:{}: {problem}", task.at.file(), task.at.line())));
        }
        let locks = task.alone || task.one_runner;
        if locks && tasks.iter().enumerate().any(|(j, t)| i != j && t.name == task.name) {
            return Err(Error::internal(format!(
                "The schedule in {}:{}: two tasks are called `{}`; give each its own with `.name(\"...\")`",
                task.at.file(),
                task.at.line(),
                task.name
            )));
        }
    }
    Ok(tasks)
}

/// `08:30` as minutes since midnight.
fn time_of_day(text: &str) -> Option<u32> {
    let (h, m) = text.trim().split_once(':')?;
    let (h, m) = (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

macro_rules! every {
    ($($(#[$doc:meta])* $name:ident $field:ident $n:literal;)*) => {$(
        $(#[$doc])*
        pub fn $name(&mut self) -> &mut Self {
            self.$field($n)
        }
    )*};
}

macro_rules! weekdays {
    ($($(#[$doc:meta])* $name:ident $day:ident;)*) => {$(
        $(#[$doc])*
        pub fn $name(&mut self) -> &mut Self {
            self.days([Weekday::$day])
        }
    )*};
}

/// How often.
impl Task {
    /// A cron expression with five fields (minute, hour, day, month,
    /// weekday): `.cron("*/5 8-17 * * MON-FRI")`.
    pub fn cron(&mut self, expression: &str) -> &mut Self {
        match Cron::parse(expression) {
            Ok(cron) => (self.cron, self.every) = (cron, None),
            Err(e) => self.problems.push(format!("`{expression}` is not a cron expression: {e}")),
        }
        self
    }

    fn seconds(&mut self, n: u32) -> &mut Self {
        let any = Cron::default();
        (self.every, self.cron.hours, self.cron.minutes) = (Some(n), any.hours, any.minutes);
        self
    }

    fn minutes(&mut self, n: u32) -> &mut Self {
        (self.every, self.cron.hours) = (None, Cron::default().hours);
        self.cron.minutes = (0..60).step_by(n as usize).fold(0, |bits, m| bits | 1 << m);
        self
    }

    fn hours(&mut self, n: u32) -> &mut Self {
        self.set_time(Some(0));
        self.cron.hours = (0..24).step_by(n as usize).fold(0, |bits, h| bits | 1 << h);
        self
    }

    /// The time of day, in minutes since midnight.
    fn set_time(&mut self, time: Option<u32>) {
        if let Some(t) = time {
            self.every = None;
            (self.cron.hours, self.cron.minutes) = (1 << (t / 60), 1 << (t % 60));
        }
    }

    fn read_time(&mut self, text: &str) -> Option<u32> {
        let time = time_of_day(text);
        if time.is_none() {
            self.problems.push(format!("`{text}` is not a time; write it like `08:30` or `17:00`"));
        }
        time
    }

    fn numbers(&mut self, what: &str, numbers: impl IntoIterator<Item = u32>, min: u32, max: u32) -> u64 {
        let mut bits = 0;
        for n in numbers {
            if (min..=max).contains(&n) {
                bits |= 1 << n;
            } else {
                self.problems.push(format!("there is no {what} {n}; use {min} to {max}"));
            }
        }
        bits
    }

    every! {
        /// Every second.
        every_second seconds 1;
        /// Every 2 seconds.
        every_two_seconds seconds 2;
        /// Every 5 seconds.
        every_five_seconds seconds 5;
        /// Every 10 seconds.
        every_ten_seconds seconds 10;
        /// Every 15 seconds.
        every_fifteen_seconds seconds 15;
        /// Every 20 seconds.
        every_twenty_seconds seconds 20;
        /// Every 30 seconds.
        every_thirty_seconds seconds 30;
        /// Every minute.
        every_minute minutes 1;
        /// Every 2 minutes.
        every_two_minutes minutes 2;
        /// Every 3 minutes.
        every_three_minutes minutes 3;
        /// Every 4 minutes.
        every_four_minutes minutes 4;
        /// Every 5 minutes.
        every_five_minutes minutes 5;
        /// Every 10 minutes.
        every_ten_minutes minutes 10;
        /// Every 15 minutes.
        every_fifteen_minutes minutes 15;
        /// Every 30 minutes.
        every_thirty_minutes minutes 30;
        /// Every hour, on the hour.
        hourly hours 1;
        /// Every 2 hours, counted from midnight.
        every_two_hours hours 2;
        /// Every 3 hours, counted from midnight.
        every_three_hours hours 3;
        /// Every 4 hours, counted from midnight.
        every_four_hours hours 4;
        /// Every 6 hours, counted from midnight.
        every_six_hours hours 6;
    }

    /// Every hour at this minute: `.hourly_at(17)`.
    pub fn hourly_at(&mut self, minute: u32) -> &mut Self {
        self.hourly();
        self.cron.minutes = self.numbers("minute", [minute], 0, 59);
        self
    }

    /// Every day at midnight.
    pub fn daily(&mut self) -> &mut Self {
        self.set_time(Some(0));
        self
    }
    /// Every day at this time: `.daily_at("13:00")`.
    pub fn daily_at(&mut self, time: &str) -> &mut Self {
        self.at(time)
    }
    /// Every day at these two hours: `.twice_daily(1, 13)`.
    pub fn twice_daily(&mut self, first: u32, second: u32) -> &mut Self {
        self.twice_daily_at(first, second, 0)
    }
    /// Every day at these two hours and this minute: `.twice_daily_at(1, 13, 15)`.
    pub fn twice_daily_at(&mut self, first: u32, second: u32, minute: u32) -> &mut Self {
        self.every = None;
        self.cron.hours = self.numbers("hour", [first, second], 0, 23) as u32;
        self.cron.minutes = self.numbers("minute", [minute], 0, 59);
        self
    }

    /// Every Sunday at midnight, or on the days you add: `.weekly().mondays()`.
    pub fn weekly(&mut self) -> &mut Self {
        if self.cron.weekdays == ALL_DAYS {
            self.cron.weekdays = 1;
        }
        self.daily()
    }
    /// Every week on this day: `.weekly_on(Weekday::Monday, "08:00")`.
    pub fn weekly_on(&mut self, day: Weekday, time: &str) -> &mut Self {
        self.days([day]).at(time)
    }

    /// The first day of every month at midnight.
    pub fn monthly(&mut self) -> &mut Self {
        self.monthly_on(1, "00:00")
    }
    /// Every month on this day: `.monthly_on(4, "15:00")`.
    pub fn monthly_on(&mut self, day: u32, time: &str) -> &mut Self {
        self.days_of_month([day]).at(time)
    }
    /// These days of every month at midnight: `.days_of_month([1, 10, 20])`.
    pub fn days_of_month(&mut self, days: impl IntoIterator<Item = u32>) -> &mut Self {
        self.cron.days = self.numbers("day", days, 1, 31) as u32;
        self.cron.last_day = false;
        self.daily()
    }
    /// Two days of every month: `.twice_monthly(1, 16, "13:00")`.
    pub fn twice_monthly(&mut self, first: u32, second: u32, time: &str) -> &mut Self {
        self.days_of_month([first, second]).at(time)
    }
    /// The last day of every month: `.last_day_of_month("15:00")`.
    pub fn last_day_of_month(&mut self, time: &str) -> &mut Self {
        (self.cron.days, self.cron.last_day) = (0, true);
        self.at(time)
    }

    /// The first day of January, April, July and October at midnight.
    pub fn quarterly(&mut self) -> &mut Self {
        self.quarterly_on(1, "00:00")
    }
    /// A day of January, April, July and October: `.quarterly_on(4, "14:00")`.
    pub fn quarterly_on(&mut self, day: u32, time: &str) -> &mut Self {
        self.cron.months = 1 << 1 | 1 << 4 | 1 << 7 | 1 << 10;
        self.monthly_on(day, time)
    }
    /// January 1st at midnight.
    pub fn yearly(&mut self) -> &mut Self {
        self.yearly_on(1, 1, "00:00")
    }
    /// Every year on this month and day: `.yearly_on(6, 1, "17:00")`.
    pub fn yearly_on(&mut self, month: u32, day: u32, time: &str) -> &mut Self {
        self.cron.months = self.numbers("month", [month], 1, 12) as u16;
        self.monthly_on(day, time)
    }
}

/// When exactly, and when not.
impl Task {
    /// The time of day: `.mondays().at("13:00")`.
    pub fn at(&mut self, time: &str) -> &mut Self {
        let time = self.read_time(time);
        self.set_time(time);
        self
    }

    /// Only on these days: `.days([Weekday::Sunday, Weekday::Wednesday])`.
    pub fn days(&mut self, days: impl IntoIterator<Item = Weekday>) -> &mut Self {
        self.cron.weekdays = days.into_iter().fold(0, |bits, d| bits | 1 << d.to_sunday_zero_offset());
        self
    }
    /// Only from Monday to Friday.
    pub fn weekdays(&mut self) -> &mut Self {
        self.cron.weekdays = 0b011_1110;
        self
    }
    /// Only on Saturday and Sunday.
    pub fn weekends(&mut self) -> &mut Self {
        self.cron.weekdays = 0b100_0001;
        self
    }

    weekdays! {
        /// Only on Mondays.
        mondays Monday;
        /// Only on Tuesdays.
        tuesdays Tuesday;
        /// Only on Wednesdays.
        wednesdays Wednesday;
        /// Only on Thursdays.
        thursdays Thursday;
        /// Only on Fridays.
        fridays Friday;
        /// Only on Saturdays.
        saturdays Saturday;
        /// Only on Sundays.
        sundays Sunday;
    }

    /// Only from one time to another, both included:
    /// `.hourly().between("08:00", "17:00")`. It may go past midnight.
    pub fn between(&mut self, from: &str, to: &str) -> &mut Self {
        self.window(from, to, true)
    }
    /// Not from one time to another: `.hourly().unless_between("23:00", "04:00")`.
    pub fn unless_between(&mut self, from: &str, to: &str) -> &mut Self {
        self.window(from, to, false)
    }
    fn window(&mut self, from: &str, to: &str, inside: bool) -> &mut Self {
        if let (Some(from), Some(to)) = (self.read_time(from), self.read_time(to)) {
            self.windows.push((from, to, inside));
        }
        self
    }

    /// The timezone of its times: `.daily_at("08:00").timezone("Asia/Kathmandu")`.
    pub fn timezone(&mut self, name: &str) -> &mut Self {
        self.timezone = Some(name.to_string());
        self
    }

    /// Only where `APP_ENV` is one of these: `.environments(["production"])`.
    pub fn environments<S: Into<String>>(&mut self, names: impl IntoIterator<Item = S>) -> &mut Self {
        self.environments = names.into_iter().map(Into::into).collect();
        self
    }

    /// Only when this gives `true`: `.when(|| async { shop_is_open().await })`.
    pub fn when<F, Fut>(&mut self, check: F) -> &mut Self
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future + Send + 'static,
        Fut::Output: Answer,
    {
        self.check(check, true)
    }
    /// Not when this gives `true`.
    pub fn skip<F, Fut>(&mut self, check: F) -> &mut Self
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future + Send + 'static,
        Fut::Output: Answer,
    {
        self.check(check, false)
    }
    fn check<F, Fut>(&mut self, check: F, wanted: bool) -> &mut Self
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future + Send + 'static,
        Fut::Output: Answer,
    {
        let check: Check = Arc::new(move || {
            let answer = check();
            Box::pin(async move { answer.await.answer() })
        });
        self.checks.push((check, wanted));
        self
    }
}

/// How it runs.
impl Task {
    /// The name in the logs and in `chy schedule:list`. By default it is the
    /// name of the function or of the job.
    pub fn name(&mut self, name: impl Into<String>) -> &mut Self {
        self.name = name.into();
        self
    }

    /// Skip a run while the one before it still goes on.
    pub fn without_overlapping(&mut self) -> &mut Self {
        self.alone = true;
        self
    }

    /// Run on one server only, when several run the app. They agree through
    /// the cache, so `CACHE_STORE` must be one they share: `redis` or `database`.
    #[cfg(feature = "db")]
    pub fn on_one_runner(&mut self) -> &mut Self {
        self.one_runner = true;
        self
    }

    /// Do this after a run without an error.
    pub fn on_success<F, Fut>(&mut self, hook: F) -> &mut Self
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.on_success.push(Arc::new(move || Box::pin(hook())));
        self
    }

    /// Do this when a run fails: `.on_failure(|error| async move { ... })`.
    pub fn on_failure<F, Fut>(&mut self, hook: F) -> &mut Self
    where
        F: Fn(Error) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.on_failure.push(Arc::new(move |e| Box::pin(hook(e))));
        self
    }
}

// ---- running -----------------------------------------------------------------------

impl Task {
    fn expression(&self) -> String {
        match self.every {
            Some(1) => "every second".into(),
            Some(n) => format!("every {n} seconds"),
            None => self.cron.to_string(),
        }
    }

    /// Whether the minute of `at` (unix seconds) is one of its minutes.
    fn matches(&self, at: i64) -> bool {
        let Some(t) = self.local(at) else {
            return false;
        };
        self.cron.matches(&t) && self.in_windows(t.hour() as u32 * 60 + t.minute() as u32)
    }

    fn local(&self, at: i64) -> Option<chyabrung_core::time::ZonedDateTime> {
        Timestamp::from_second(at).ok()?.in_tz(self.timezone.as_deref().unwrap_or("UTC")).ok()
    }

    fn in_windows(&self, now: u32) -> bool {
        self.windows.iter().all(|&(from, to, inside)| {
            let within = if from <= to { (from..=to).contains(&now) } else { now >= from || now <= to };
            within == inside
        })
    }

    /// Whether it runs between two moments (unix seconds, the first left out).
    fn is_due(&self, last: i64, now: i64) -> bool {
        match self.every {
            Some(n) => now.div_euclid(n.into()) > last.div_euclid(n.into()) && self.matches(now),
            None => now.div_euclid(60) > last.div_euclid(60) && self.matches(now),
        }
    }

    /// The next time after `now` (unix seconds).
    fn next(&self, now: i64) -> Option<i64> {
        if let Some(n) = self.every {
            let next = (now.div_euclid(n.into()) + 1) * i64::from(n);
            if self.matches(next) {
                return Some(next);
            }
        }
        let mut at = (now.div_euclid(60) + 1) * 60;
        let end = at + 5 * 366 * 86_400;
        while at < end {
            let t = self.local(at)?;
            let minute = t.hour() as i64 * 60 + t.minute() as i64;
            at += if !self.cron.matches_day(&t) {
                // An hour less, for days on which the clocks change.
                (1440 - minute - 60).max(1) * 60
            } else if !self.cron.matches_hour(&t) {
                (60 - minute % 60) * 60
            } else if self.cron.matches(&t) && self.in_windows(minute as u32) {
                return Some(at);
            } else {
                60
            };
        }
        None
    }

    async fn is_wanted(&self) -> Result<bool> {
        for (check, wanted) in &self.checks {
            if check().await? != *wanted {
                return Ok(false);
            }
        }
        Ok(true)
    }

    async fn run(&self, service: &AppService) {
        let started = std::time::Instant::now();
        let run = std::panic::AssertUnwindSafe(service.run(&self.run));
        let result = run.catch_unwind().await.unwrap_or_else(|_| Err(Error::internal("it panicked")));
        match result {
            Ok(()) => {
                tracing::info!(task = %self.name, "scheduled task done in {:?}", started.elapsed());
                for hook in &self.on_success {
                    service.scope(hook()).await;
                }
            }
            Err(e) => self.failed(service, e).await,
        }
    }

    async fn failed(&self, service: &AppService, e: Error) {
        tracing::error!(task = %self.name, "scheduled task failed: {}", e.message());
        for hook in &self.on_failure {
            service.scope(hook(Error::new(e.status(), e.message()))).await;
        }
    }

    /// One run at `at`, if nothing speaks against it.
    async fn start(self, service: AppService, at: i64) {
        // Runs within a minute never overlap, like those told not to.
        if (self.alone || self.every.is_some()) && self.running.swap(true, Ordering::SeqCst) {
            return tracing::debug!(task = %self.name, "skipped: the run before it still goes on");
        }
        let done = Done(self.running.clone());
        match service.scope(self.is_wanted()).await {
            Ok(true) => self.locked(&service, at).await,
            Ok(false) => tracing::debug!(task = %self.name, "skipped by `when` or `skip`"),
            Err(e) => self.failed(&service, e).await,
        }
        drop(done);
    }

    #[cfg(not(feature = "db"))]
    async fn locked(&self, service: &AppService, _: i64) {
        self.run(service).await;
    }

    #[cfg(feature = "db")]
    async fn locked(&self, service: &AppService, at: i64) {
        use chyabrung_db::Cache;
        let key = format!("chy:schedule:{}", self.name);
        if self.one_runner {
            let first = service.scope(Cache::add(&format!("{key}:{at}"), true, Duration::from_secs(3600))).await;
            match first {
                Ok(true) => {}
                Ok(false) => return tracing::debug!(task = %self.name, "skipped: another server runs it"),
                Err(e) => return self.failed(service, e).await,
            }
        }
        if !self.alone {
            return self.run(service).await;
        }
        // Renewed while it runs, so that a crash frees it soon.
        let lock = match service.scope(async { Cache::lock(&key, LOCK) }).await {
            Ok(lock) => lock,
            Err(e) => return self.failed(service, e).await,
        };
        match service.scope(lock.acquire()).await {
            Ok(true) => {}
            Ok(false) => return tracing::debug!(task = %self.name, "skipped: another server still runs it"),
            Err(e) => return self.failed(service, e).await,
        }
        let renew = async {
            loop {
                tokio::time::sleep(LOCK / 4).await;
                if let Err(e) = service.scope(lock.refresh()).await {
                    tracing::warn!(task = %self.name, "could not renew the lock of a scheduled task: {}", e.message());
                }
            }
        };
        tokio::select! {
            _ = self.run(service) => {}
            () = renew => {}
        }
        if let Err(e) = service.scope(lock.release()).await {
            tracing::warn!(task = %self.name, "could not release the lock of a scheduled task: {}", e.message());
        }
    }
}

/// How long the lock of a task outlives a crash.
#[cfg(feature = "db")]
const LOCK: Duration = Duration::from_secs(120);

/// Marks a run as over, also when it panics.
struct Done(Arc<AtomicBool>);

impl Drop for Done {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

fn now_ms() -> i64 {
    chyabrung_core::clock::now_ms()
}

/// Run the tasks until `stop`, then wait for those that are running.
async fn run(tasks: Vec<Task>, service: AppService, mut stop: watch::Receiver<bool>) {
    if tasks.is_empty() {
        return;
    }
    tracing::info!(tasks = tasks.len(), "▐╳╳▌ scheduler started");
    let step = if tasks.iter().any(|t| t.every.is_some()) { 1000 } else { 60_000 };
    let mut running = tokio::task::JoinSet::new();
    let mut last = now_ms().div_euclid(1000);
    loop {
        let wait = step - now_ms().rem_euclid(step);
        tokio::select! {
            () = tokio::time::sleep(Duration::from_millis(wait.unsigned_abs())) => {}
            _ = stop.wait_for(|stop| *stop) => break,
        }
        while running.try_join_next().is_some() {}
        let now = now_ms().div_euclid(1000);
        // The clock was set back, or the timer was a little early.
        if now <= last {
            continue;
        }
        for task in tasks.iter().filter(|t| t.is_due(last, now)) {
            let unit = task.every.map_or(60, i64::from);
            running.spawn(task.clone().start(service.clone(), now.div_euclid(unit) * unit));
        }
        last = now;
    }
    while running.join_next().await.is_some() {}
    tracing::info!("scheduler stopped");
}

/// One line of `chy schedule:list`.
#[doc(hidden)]
#[derive(Debug, serde::Serialize)]
pub struct TaskInfo {
    name: String,
    when: String,
    timezone: String,
    next: Option<String>,
}

fn info(task: &Task, now: i64) -> TaskInfo {
    let next = task.next(now).and_then(|at| task.local(at));
    TaskInfo {
        name: task.name.clone(),
        when: task.expression(),
        timezone: task.timezone.clone().unwrap_or_default(),
        next: next.map(|t| format!("{} ({})", t.format("%Y-%m-%d %H:%M"), t.for_humans())),
    }
}

/// Answer `chy schedule:list` and `chy schedule:run`.
async fn answer(tasks: Vec<Task>, service: AppService, asked: String) {
    let Some(name) = asked.strip_prefix("run:") else {
        let now = now_ms().div_euclid(1000);
        let list: Vec<TaskInfo> = tasks.iter().map(|t| info(t, now)).collect();
        println!("CHY_SCHEDULE_JSON:{}", serde_json::to_string(&list).unwrap_or_default());
        return;
    };
    let Some(task) = tasks.iter().find(|t| t.name == name) else {
        let names: Vec<&str> = tasks.iter().map(|t| t.name.as_str()).collect();
        eprintln!("there is no task `{name}`; the schedule has: {}", names.join(", "));
        std::process::exit(1);
    };
    if let Err(e) = service.run(&task.run).await {
        eprintln!("{name} failed: {}", e.message());
        std::process::exit(1);
    }
}

/// Adds `.schedule(...)` to [`App`].
pub trait ScheduleApp {
    /// Run tasks at certain times, inside the app. Pass a function or a
    /// closure. Called more than once, such as by a plugin, all tasks run. See [`crate::schedule`].
    ///
    /// ```
    /// # use chyabrung::prelude::*;
    /// App::new().schedule(|schedule| {
    ///     schedule.call(|| async { println!("Good morning") }).daily_at("08:00");
    /// });
    /// ```
    fn schedule(self, tasks: impl FnOnce(&mut Schedule)) -> Self;
}

impl ScheduleApp for App {
    fn schedule(self, tasks: impl FnOnce(&mut Schedule)) -> Self {
        let mut schedule = Schedule::default();
        tasks(&mut schedule);
        let add = |planned: &Planned| planned.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner).extend(schedule.finish());
        // A plugin has added tasks already: they run as one schedule.
        if let Some(planned) = self.state_map().get::<Planned>() {
            add(planned);
            return self;
        }
        let planned = Planned::default();
        add(&planned);
        self.state(planned.clone()).on_serve(move |service, stop| {
            let mut tasks = checked(std::mem::take(&mut *planned.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner)))?;
            if let Some(asked) = chyabrung_core::config::env_value("CHY_SCHEDULE") {
                return Ok(Box::pin(answer(tasks, service, asked)));
            }
            let env = chyabrung_core::config::environment().to_string();
            tasks.retain(|t| t.environments.is_empty() || t.environments.contains(&env));
            #[cfg(feature = "db")]
            if tasks.iter().any(|t| t.one_runner) && service.state::<chyabrung_db::CacheStore>().is_none() {
                let store = chyabrung_core::config::env_value("CACHE_STORE").unwrap_or_else(|| "memory".into());
                if matches!(store.as_str(), "memory" | "file" | "null") {
                    tracing::warn!("`on_one_runner` needs a cache that all servers share, but CACHE_STORE is `{store}`: use `redis` or `database`");
                }
            }
            Ok(Box::pin(run(tasks, service, stop)))
        })
    }
}

#[cfg(test)]
mod tests;
