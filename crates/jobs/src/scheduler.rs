//! A cron task scheduler.
//!
//! ```no_run
//! # use chyabrung_jobs::Scheduler;
//! # use std::time::Duration;
//! # async fn run() {
//! Scheduler::new()
//!     .cron("*/5 * * * *", "cleanup", || async { tracing::info!("cleaning up"); Ok(()) })
//!     .unwrap()
//!     .every(Duration::from_secs(30), "heartbeat", || async { Ok(()) })
//!     .run_until(chyabrung_core::shutdown_signal())
//!     .await;
//! # }
//! ```
//!
//! Cron expressions may have 5 fields (`min hour dom mon dow`), 6 fields
//! (with seconds first) or 7 (with year). Times are UTC.

use chrono::{DateTime, Utc};
use chyabrung_core::{Error, Result};
use futures_util::future::BoxFuture;
use std::future::Future;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

type TaskFn = Arc<dyn Fn() -> BoxFuture<'static, Result<()>> + Send + Sync>;

enum When {
    Cron(Box<cron::Schedule>),
    Every(Duration),
}

struct Task {
    name: String,
    when: When,
    f: TaskFn,
    next: Option<DateTime<Utc>>,
}

/// Runs tasks on cron schedules or fixed intervals.
#[derive(Default)]
pub struct Scheduler {
    tasks: Vec<Task>,
}

impl std::fmt::Debug for Scheduler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<&str> = self.tasks.iter().map(|t| t.name.as_str()).collect();
        f.debug_struct("Scheduler").field("tasks", &names).finish()
    }
}

/// Convert a 5-field cron expression to the 6-field form (seconds first).
pub fn normalize_cron(expr: &str) -> String {
    let fields = expr.split_whitespace().count();
    if fields == 5 {
        format!("0 {expr}")
    } else {
        expr.to_string()
    }
}

impl Scheduler {
    /// An empty scheduler.
    pub fn new() -> Self {
        Self::default()
    }

    /// Run `f` on a cron schedule.
    pub fn cron<F, Fut>(mut self, expr: &str, name: &str, f: F) -> Result<Self>
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        let schedule = cron::Schedule::from_str(&normalize_cron(expr))
            .map_err(|e| Error::internal(format!("Invalid cron expression `{expr}` for task `{name}`: {e}")))?;
        self.tasks.push(Task {
            name: name.into(),
            when: When::Cron(Box::new(schedule)),
            f: Arc::new(move || Box::pin(f())),
            next: None,
        });
        Ok(self)
    }

    /// Run `f` every `interval`.
    pub fn every<F, Fut>(mut self, interval: Duration, name: &str, f: F) -> Self
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        self.tasks.push(Task {
            name: name.into(),
            when: When::Every(interval),
            f: Arc::new(move || Box::pin(f())),
            next: None,
        });
        self
    }

    fn compute_next(when: &When, after: DateTime<Utc>) -> Option<DateTime<Utc>> {
        match when {
            When::Cron(s) => s.after(&after).next(),
            When::Every(d) => chrono::Duration::from_std(*d).ok().map(|d| after + d),
        }
    }

    /// Upcoming fire times for a task (for `chy schedule:list`).
    pub fn upcoming(&self, name: &str, n: usize) -> Vec<DateTime<Utc>> {
        let Some(t) = self.tasks.iter().find(|t| t.name == name) else { return vec![] };
        let mut out = Vec::new();
        let mut cur = Utc::now();
        for _ in 0..n {
            match Self::compute_next(&t.when, cur) {
                Some(x) => {
                    out.push(x);
                    cur = x;
                }
                None => break,
            }
        }
        out
    }

    /// Task names.
    pub fn task_names(&self) -> Vec<String> {
        self.tasks.iter().map(|t| t.name.clone()).collect()
    }

    /// Run until `shutdown` resolves. Each task runs in its own Tokio task;
    /// a slow run does not delay other tasks.
    pub async fn run_until(mut self, shutdown: impl Future<Output = ()> + Send) {
        let mut shutdown = std::pin::pin!(shutdown);
        let now = Utc::now();
        for t in &mut self.tasks {
            t.next = Self::compute_next(&t.when, now);
        }
        tracing::info!(tasks = self.tasks.len(), "🥁 scheduler started");
        loop {
            let Some(soonest) = self.tasks.iter().filter_map(|t| t.next).min() else {
                tracing::warn!("scheduler has no upcoming tasks");
                return;
            };
            let wait = (soonest - Utc::now()).to_std().unwrap_or(Duration::ZERO);
            tokio::select! {
                _ = tokio::time::sleep(wait) => {},
                _ = &mut shutdown => { tracing::info!("scheduler stopped"); return; }
            }
            let now = Utc::now();
            for t in &mut self.tasks {
                if t.next.map(|n| n <= now).unwrap_or(false) {
                    let f = t.f.clone();
                    let name = t.name.clone();
                    tokio::spawn(async move {
                        if let Err(e) = f().await {
                            tracing::error!(task = %name, "scheduled task failed: {e}");
                        }
                    });
                    t.next = Self::compute_next(&t.when, now);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    #[test]
    fn cron_parsing() {
        assert_eq!(normalize_cron("*/5 * * * *"), "0 */5 * * * *");
        let s = Scheduler::new().cron("0 3 * * *", "nightly", || async { Ok(()) }).unwrap();
        let up = s.upcoming("nightly", 2);
        assert_eq!(up.len(), 2);
        assert_eq!(up[1] - up[0], chrono::Duration::days(1));
        assert!(Scheduler::new().cron("not cron", "x", || async { Ok(()) }).is_err());
    }

    #[tokio::test]
    async fn every_runs() {
        let n = Arc::new(AtomicU32::new(0));
        let n2 = n.clone();
        let s = Scheduler::new().every(Duration::from_millis(20), "tick", move || {
            let n = n2.clone();
            async move {
                n.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        });
        s.run_until(tokio::time::sleep(Duration::from_millis(130))).await;
        assert!(n.load(Ordering::SeqCst) >= 3);
    }
}
